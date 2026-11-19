#![forbid(unsafe_code)]
//! The headless bridge between `openchumsd` and the extracted harness (SPEC §4.3, ADR-0035).
//!
//! It reads length-prefixed frames, keeps disposable engine sessions and runs each turn as the
//! pinned Codex sampling loop does (`core/src/session/turn.rs`): stream one model response, run
//! the function calls it ends with, append their outputs and sample again until the model answers
//! without a call. The only tools are the session gateway's (E1); a call reaches nothing else.
mod auth;
mod turn;
pub mod worker;

use codex_api::responses_client::ResponsesClient;
use openchums_protocol::*;
use std::{
    collections::HashMap,
    io,
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::{mpsc, oneshot},
    task::AbortHandle,
};
use worker::WorkerSandbox;

pub use turn::{GatewayTools, function_name};

/// What the bridge can use to reach the model, and whether it may run workers.
pub struct Harness {
    auth: Arc<auth::Auth>,
    workers: Workers,
}

enum Workers {
    /// Probe the host for the worker sandbox when serving starts.
    Detect,
    Disabled,
    Ready(Option<WorkerSandbox>),
}

impl Harness {
    /// The production bridge: the pinned subscription endpoints, signed out until the runtime
    /// authenticates it or the user signs in.
    pub fn signed_out() -> Self {
        Self::with(auth::Endpoints::Production, None)
    }

    /// A test bridge that streams through this client, always signed in, with no catalog.
    pub fn with_client(client: ResponsesClient) -> Self {
        Self::with(auth::Endpoints::Fixed(Arc::new(client)), None)
    }

    /// A bridge whose Responses, models and sign-in paths go to a synthetic loopback server. With
    /// `signed_in`, it starts with synthetic tokens that never expire.
    #[cfg(any(test, feature = "synthetic"))]
    pub fn loopback(addr: std::net::SocketAddr, signed_in: bool) -> Self {
        let tokens = signed_in.then(|| codex_api::login::Tokens {
            id_token: "synthetic-id-token".into(),
            access_token: "synthetic-access-token".into(),
            refresh_token: "synthetic-refresh-token".into(),
            account_id: "synthetic-account".into(),
        });
        Self::with(auth::Endpoints::Loopback(addr), tokens)
    }

    fn with(endpoints: auth::Endpoints, tokens: Option<codex_api::login::Tokens>) -> Self {
        Self {
            auth: Arc::new(auth::Auth::new(endpoints, tokens)),
            workers: Workers::Detect,
        }
    }

    /// Refresh the credentials once before their first use, whatever their expiry.
    pub fn refresh_first(self) -> Self {
        self.auth.refresh_first();
        self
    }

    /// Never offer the built-in worker, whatever the host supports.
    pub fn without_workers(mut self) -> Self {
        self.workers = Workers::Disabled;
        self
    }

    fn worker(&self) -> Option<&WorkerSandbox> {
        match &self.workers {
            Workers::Ready(w) => w.as_ref(),
            _ => None,
        }
    }
}

type Out = mpsc::Sender<BridgeFrame<BridgeReply>>;

struct ActiveTurn {
    turn_id: TurnId,
    request_id: PositiveInt,
    abort: AbortHandle,
}

pub(crate) struct Session {
    spec: SessionSpec,
    tools: Option<GatewayTools>,
    /// One continuation per model (SPEC §7.6): a specialist turn does not rewrite the base model's.
    history: tokio::sync::Mutex<HashMap<String, Vec<serde_json::Value>>>,
    active: Mutex<Option<ActiveTurn>>,
    worker: Option<WorkerSandbox>,
    /// The engine-side approval the running turn waits for: its ID and where the answer goes.
    approval: Mutex<Option<(String, oneshot::Sender<ApprovalDecision>)>>,
}

impl Session {
    /// Takes the active turn if it is `turn_id`; whoever takes it reports its end.
    fn take_turn(&self, turn_id: &TurnId) -> Option<ActiveTurn> {
        let mut active = self.active.lock().expect("turn lock");
        if active.as_ref().is_some_and(|t| &t.turn_id == turn_id) {
            active.take()
        } else {
            None
        }
    }
}

fn reply(request_id: PositiveInt, body: BridgeReply) -> BridgeFrame<BridgeReply> {
    BridgeFrame {
        version: BridgeVersion,
        request_id,
        body,
    }
}

fn error(code: ErrorCode, message: &str) -> BridgeReply {
    BridgeReply::Error {
        error: ErrorEnvelope::new(code, message).expect("static error"),
    }
}

/// Serve one daemon connection until it closes. Clean EOF between frames ends the bridge; a
/// malformed frame is an error and the caller exits without echoing its content.
pub async fn serve(
    mut input: impl AsyncRead + Unpin,
    mut output: impl AsyncWrite + Unpin + Send + 'static,
    mut harness: Harness,
) -> io::Result<()> {
    if matches!(harness.workers, Workers::Detect) {
        harness.workers = Workers::Ready(WorkerSandbox::detect().await);
    }
    let (tx, mut rx) = mpsc::channel::<BridgeFrame<BridgeReply>>(256);
    let writer = tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            output
                .write_all(&frame.encode().map_err(io::Error::other)?)
                .await?;
            output.flush().await?;
        }
        io::Result::Ok(())
    });
    let mut sessions: HashMap<SessionId, Arc<Session>> = HashMap::new();
    let result = read_loop(&mut input, &tx, &harness, &mut sessions).await;
    for session in sessions.values() {
        if let Some(turn) = session.active.lock().expect("turn lock").take() {
            turn.abort.abort();
        }
        if let Some(tools) = &session.tools {
            tools.close().await;
        }
    }
    drop(tx);
    let written = writer.await.map_err(io::Error::other)?;
    result.and(written)
}

async fn read_loop(
    input: &mut (impl AsyncRead + Unpin),
    tx: &Out,
    harness: &Harness,
    sessions: &mut HashMap<SessionId, Arc<Session>>,
) -> io::Result<()> {
    loop {
        let mut header = [0; 4];
        if input.read(&mut header[..1]).await? == 0 {
            return Ok(());
        }
        input.read_exact(&mut header[1..]).await?;
        let length = bridge_body_length(header).map_err(io::Error::other)?;
        let mut bytes = vec![0; length];
        input.read_exact(&mut bytes).await?;
        let request = BridgeFrame::<BridgeCommand>::decode(header, &bytes).map_err(io::Error::other)?;
        let id = request.request_id;
        let answer = match request.body {
            BridgeCommand::Capabilities {} => {
                let replies = auth::Replies { tx, request_id: id };
                let (state, models, discovery) = harness.auth.catalog(&replies).await;
                Some(BridgeReply::Capabilities {
                    capabilities: capabilities(harness, state, models, discovery),
                })
            }
            BridgeCommand::Configure { models } => {
                harness.auth.configure(models);
                Some(BridgeReply::Ack {})
            }
            BridgeCommand::Authenticate { credentials } => {
                Some(match harness.auth.authenticate(&credentials) {
                    Ok(()) => BridgeReply::Ack {},
                    Err(message) => error(ErrorCode::InvalidArgument, message),
                })
            }
            BridgeCommand::SignIn {} => {
                tokio::spawn(sign_in(harness.auth.clone(), tx.clone(), id));
                None
            }
            BridgeCommand::SignOut {} => {
                if let Some(tokens) = harness.auth.sign_out()
                    && let Ok(login) = harness.auth.login()
                {
                    // Forgetting does not wait on the issuer; revocation is best effort.
                    let _ =
                        tokio::time::timeout(std::time::Duration::from_secs(10), login.revoke(&tokens)).await;
                }
                Some(BridgeReply::Ack {})
            }
            BridgeCommand::Start { spec } => Some(start(harness, sessions, *spec).await),
            BridgeCommand::Send { session_id, input } => send(harness, sessions, tx, id, &session_id, input),
            BridgeCommand::Interrupt { session_id, turn_id } => {
                if let Some(session) = sessions.get(&session_id)
                    && let Some(turn) = session.take_turn(&turn_id)
                {
                    turn.abort.abort();
                    let end = turn::turn_end(TurnStatus::Interrupted, None);
                    let event = BridgeReply::Event { turn_id, event: end };
                    send_frame(tx, reply(turn.request_id, event)).await?;
                }
                // Interrupting a turn that already ended is not an error.
                Some(BridgeReply::Ack {})
            }
            // Engine-side approvals come from sandboxed workers (S-083); none can be pending yet.
            BridgeCommand::Answer {
                session_id,
                turn_id,
                approval_id,
                decision,
            } => {
                let waiting = sessions.get(&session_id).and_then(|s| {
                    let current = s
                        .active
                        .lock()
                        .expect("turn lock")
                        .as_ref()
                        .map(|t| t.turn_id.clone());
                    let mut approval = s.approval.lock().expect("approval lock");
                    let matches = current.as_ref() == Some(&turn_id)
                        && approval
                            .as_ref()
                            .is_some_and(|(id, _)| id == approval_id.as_str());
                    if matches { approval.take() } else { None }
                });
                Some(match waiting {
                    Some((_, answer)) => {
                        let _ = answer.send(decision);
                        BridgeReply::Ack {}
                    }
                    None => error(ErrorCode::NotFound, "No approval is pending."),
                })
            }
            BridgeCommand::RunWorker { session_id, command } => {
                run_worker(sessions.get(&session_id).cloned(), tx, id, command)
            }
            BridgeCommand::Close { session_id } => Some(match sessions.remove(&session_id) {
                Some(session) => {
                    if let Some(turn) = session.active.lock().expect("turn lock").take() {
                        turn.abort.abort();
                    }
                    if let Some(tools) = &session.tools {
                        tools.close().await;
                    }
                    BridgeReply::Ack {}
                }
                None => error(ErrorCode::NotFound, "Engine session is unavailable."),
            }),
        };
        if let Some(body) = answer {
            send_frame(tx, reply(id, body)).await?;
        }
    }
}

/// Runs one command for the runtime in the session's sandboxed worker (ADR-0053). The runtime has
/// already decided the run (ADR-0052), so nothing is asked; the answer follows when the worker ends.
fn run_worker(
    session: Option<Arc<Session>>,
    tx: &Out,
    id: PositiveInt,
    command: Vec<String>,
) -> Option<BridgeReply> {
    let Some(session) = session else {
        return Some(error(ErrorCode::NotFound, "Engine session is unavailable."));
    };
    let Some(worker) = session.worker.clone() else {
        return Some(error(
            ErrorCode::FailedPrecondition,
            "This host cannot confine workers, so none run.",
        ));
    };
    if command.is_empty() {
        return Some(error(ErrorCode::InvalidArgument, "The command is empty."));
    }
    let workspace = std::path::PathBuf::from(session.spec.workspace_dir.as_str());
    if !workspace.is_dir() {
        return Some(error(
            ErrorCode::FailedPrecondition,
            "The task workspace does not exist.",
        ));
    }
    let tx = tx.clone();
    tokio::spawn(async move {
        let out = worker.run(&workspace, &command, worker::WORKER_TIMEOUT).await;
        let result = WorkerResult {
            exit_code: out.exit_code,
            stdout: out.stdout,
            stderr: out.stderr,
            timed_out: out.timed_out,
        };
        let _ = send_frame(&tx, reply(id, BridgeReply::WorkerResult { result })).await;
    });
    None
}

async fn send_frame(tx: &Out, frame: BridgeFrame<BridgeReply>) -> io::Result<()> {
    tx.send(frame)
        .await
        .map_err(|_| io::Error::other("bridge output closed"))
}

async fn start(
    harness: &Harness,
    sessions: &mut HashMap<SessionId, Arc<Session>>,
    spec: SessionSpec,
) -> BridgeReply {
    if !harness.auth.signed_in() {
        return BridgeReply::Error {
            error: ErrorEnvelope::blocked(
                BlockedReason::AuthRequired,
                "Sign in to ChatGPT through OpenChums to start a session.",
            )
            .expect("static error"),
        };
    }
    if sessions.contains_key(&spec.session_id) {
        return error(ErrorCode::Conflict, "The engine session is already open.");
    }
    let tools = match &spec.gateway {
        Some(gateway) => match GatewayTools::connect(gateway).await {
            Ok(tools) => Some(tools),
            Err(message) => return error(ErrorCode::Unavailable, message),
        },
        None => None,
    };
    let worker = tools.as_ref().and_then(|_| harness.worker()).cloned();
    if let Some(tools) = &tools
        && worker.is_some()
        && tools.has_function(turn::EXEC_FUNCTION)
    {
        tools.close().await;
        return error(ErrorCode::Conflict, "A gateway tool shadows the built-in worker.");
    }
    sessions.insert(
        spec.session_id.clone(),
        Arc::new(Session {
            spec,
            tools,
            history: tokio::sync::Mutex::new(HashMap::new()),
            active: Mutex::new(None),
            worker,
            approval: Mutex::new(None),
        }),
    );
    BridgeReply::Ack {}
}

/// Starts the turn and returns no direct answer: its events and terminal turn end carry the
/// request ID (ADR-0035).
fn send(
    harness: &Harness,
    sessions: &HashMap<SessionId, Arc<Session>>,
    tx: &Out,
    request_id: PositiveInt,
    session_id: &SessionId,
    input: TurnInput,
) -> Option<BridgeReply> {
    let (true, Some(session)) = (harness.auth.signed_in(), sessions.get(session_id).cloned()) else {
        return Some(error(ErrorCode::NotFound, "Engine session is unavailable."));
    };
    let mut active = session.active.lock().expect("turn lock");
    if active.is_some() {
        return Some(error(
            ErrorCode::Conflict,
            "A turn is already running in this session.",
        ));
    }
    let turn_id = input.turn_id.clone();
    let task = tokio::spawn({
        let auth = harness.auth.clone();
        let session = session.clone();
        let tx = tx.clone();
        let turn_id = turn_id.clone();
        async move {
            let events = turn::Events {
                tx: tx.clone(),
                request_id,
                turn_id: turn_id.clone(),
            };
            let end = turn::run(&session, &auth, input, &events).await;
            if session.take_turn(&turn_id).is_some() {
                let _ = tx
                    .send(reply(request_id, BridgeReply::Event { turn_id, event: end }))
                    .await;
            }
        }
    });
    *active = Some(ActiveTurn {
        turn_id,
        request_id,
        abort: task.abort_handle(),
    });
    None
}

/// Device sign-in: report the code at once, then the credentials when the user has approved.
async fn sign_in(auth: Arc<auth::Auth>, tx: Out, request_id: PositiveInt) {
    let replies = auth::Replies { tx: &tx, request_id };
    let failed = |message: &str| BridgeReply::Error {
        error: ErrorEnvelope::blocked(BlockedReason::AuthRequired, message).expect("static error"),
    };
    let login = match auth.login() {
        Ok(login) => login,
        Err(_) => return replies.send(failed("Sign-in is unavailable right now.")).await,
    };
    let code = match login.request_device_code().await {
        Ok(code) => code,
        Err(codex_api::login::LoginError::NotEnabled) => {
            return replies
                .send(failed("Device sign-in is not enabled for this account."))
                .await;
        }
        Err(_) => return replies.send(failed("Sign-in is unavailable right now.")).await,
    };
    let (Ok(verification_url), Ok(user_code)) = (
        NonEmpty::new(code.verification_url.clone()),
        NonEmpty::new(code.user_code.clone()),
    ) else {
        return replies
            .send(failed("The sign-in service answered without a code."))
            .await;
    };
    replies
        .send(BridgeReply::SignInStarted {
            sign_in: EngineSignIn {
                verification_url,
                user_code,
            },
        })
        .await;
    let body = match login
        .complete_device_code(&code, codex_api::login::DEVICE_CODE_LIFETIME)
        .await
    {
        Ok(tokens) => match auth::credentials(&tokens) {
            Some(credentials) => {
                auth.set_tokens(tokens);
                BridgeReply::SignedIn { credentials }
            }
            None => failed("The sign-in service returned incomplete tokens."),
        },
        Err(codex_api::login::LoginError::Expired) => failed("The sign-in code expired before it was used."),
        Err(codex_api::login::LoginError::NoAccount) => failed("This sign-in names no ChatGPT account."),
        Err(_) => failed("Sign-in could not be completed."),
    };
    replies.send(body).await;
}

fn capabilities(
    harness: &Harness,
    state: AuthState,
    models: Vec<AvailableModel>,
    discovery: Option<ModelDiscovery>,
) -> EngineCapabilities {
    // S-097 verified the key and these optional counters on the authenticated subscription transport.
    let signed_in = state == AuthState::SignedIn;
    EngineCapabilities {
        engine: NonEmpty::new("codex").expect("static engine name"),
        protocol_version: PositiveInt::new(ISOLATED_ROUTING_ENGINE_VERSION).expect("static engine version"),
        auth: EngineAuth {
            method: AuthMethod::Chatgpt,
            state,
        },
        models,
        cache: EngineCacheCapabilities {
            prompt_cache_key: if signed_in { Support::Supported } else { Support::Unverified },
            explicit_breakpoints: Support::Unverified,
            retention: Support::Unverified,
            appended_effort_update: Support::Unverified,
        },
        usage_metrics: UsageMetrics {
            input_tokens: signed_in,
            cached_input_tokens: signed_in,
            cache_write_tokens: signed_in,
            output_tokens: signed_in,
            reasoning_tokens: signed_in,
            quota: signed_in,
        },
        sandbox: SandboxCapabilities {
            workers_enforced: harness.worker().is_some(),
            detail: match harness.worker() {
                Some(_) if cfg!(windows) => "Windows PSEC confines workers to the task workspace, with no network or credentials.",
                Some(_) => "Workers run under bubblewrap: no network, no credentials, writes only in the task workspace.",
                None => "No worker sandbox is enforced on this host, so built-in workers are disabled (E2).",
            }
            .into(),
        },
        discovery,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        pin::Pin,
        task::{Context, Poll},
        time::Duration,
    };
    use tokio::io::ReadBuf;

    #[tokio::test]
    async fn bridge_flushes_reply_before_reading_the_next_frame() {
        // The daemon waits for each reply with its input still open.
        let (mut daemon, bridge_in) = tokio::io::duplex(1024);
        let (bridge_out, mut replies) = tokio::io::duplex(1024);
        tokio::spawn(serve(bridge_in, bridge_out, Harness::signed_out()));
        let frame = BridgeFrame {
            version: BridgeVersion,
            request_id: PositiveInt::new(1).unwrap(),
            body: BridgeCommand::Capabilities {},
        }
        .encode()
        .unwrap();
        daemon.write_all(&frame).await.unwrap();
        let mut header = [0; 4];
        tokio::time::timeout(Duration::from_secs(5), replies.read_exact(&mut header))
            .await
            .expect("reply arrives while the input stays open")
            .unwrap();
        assert!(bridge_body_length(header).is_ok());
    }

    #[tokio::test]
    async fn oversized_header_fails_before_reading_body() {
        struct Header(std::io::Cursor<[u8; 4]>);
        impl AsyncRead for Header {
            fn poll_read(
                mut self: Pin<&mut Self>,
                _: &mut Context<'_>,
                dst: &mut ReadBuf<'_>,
            ) -> Poll<io::Result<()>> {
                assert!(self.0.position() < 4, "attempted to read oversized body");
                let n = std::io::Read::read(&mut self.0, dst.initialize_unfilled())?;
                dst.advance(n);
                Poll::Ready(Ok(()))
            }
        }
        let header = (MAX_BRIDGE_BODY as u32 + 1).to_be_bytes();
        let result = serve(
            Header(std::io::Cursor::new(header)),
            tokio::io::sink(),
            Harness::signed_out(),
        )
        .await;
        assert!(result.is_err());
    }

    #[test]
    fn e1_gateway_tool_names_map_to_function_names_or_are_refused() {
        assert_eq!(function_name("chum.status").as_deref(), Some("chum__status"));
        assert_eq!(
            function_name("mail-x.send_now").as_deref(),
            Some("mail-x__send_now")
        );
        assert_eq!(function_name(&format!("a.{}", "b".repeat(62))), None);
        assert_eq!(function_name(""), None);
    }
}
