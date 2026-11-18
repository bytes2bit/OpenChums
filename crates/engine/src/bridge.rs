//! The Codex engine: the daemon's side of the headless bridge (SPEC §4.3, ADR-0035, ADR-0039).
//!
//! `BridgeEngine` runs `openchums-bridge --stdio` as a child with private pipes, a cleared
//! environment and its working directory in the runtime's harness state folder. Frames are matched
//! to callers by request ID. When the child exits, every caller waiting on it gets an error and the
//! next call starts a new child; sessions on the old child are gone, and the runtime rebuilds them
//! from its own records (E5).
use openchums_core::*;
use openchums_protocol::*;
use std::{
    collections::HashMap,
    ffi::OsString,
    path::PathBuf,
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::{mpsc, oneshot},
};

/// How long a request other than a turn may wait for its answer.
const REPLY_TIMEOUT: Duration = Duration::from_secs(60);

/// How to launch the bridge.
#[derive(Clone, Debug)]
pub struct BridgeConfig {
    pub program: PathBuf,
    /// Arguments after `--stdio`. Empty in production; tests pass the synthetic transport flag.
    pub extra_args: Vec<OsString>,
    /// The harness's own state folder under the runtime home; the child's working directory.
    pub state_dir: PathBuf,
}

fn unavailable(message: &str) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::Unavailable, message).expect("static error")
}

enum Waiter {
    Reply(oneshot::Sender<BridgeReply>),
    Turn(mpsc::UnboundedSender<BridgeReply>),
}

struct Connection {
    stdin: tokio::sync::Mutex<ChildStdin>,
    waiters: Mutex<HashMap<u64, Waiter>>,
    next_id: AtomicU64,
    alive: AtomicBool,
    child: Mutex<Option<Child>>,
}

impl Connection {
    fn spawn(config: &BridgeConfig) -> PortResult<Arc<Self>> {
        std::fs::create_dir_all(&config.state_dir)
            .map_err(|_| unavailable("The engine state folder cannot be created."))?;
        let mut command = Command::new(&config.program);
        command
            .arg("--stdio")
            .args(&config.extra_args)
            .current_dir(&config.state_dir)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Bridge diagnostics are content-free, but they are not log lines; drop them.
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // The platform TLS stack needs these to find the system's certificates; nothing else from
        // the daemon's environment reaches the harness (no API keys, no personal Codex settings).
        for key in [
            "SystemRoot",
            "SYSTEMROOT",
            "windir",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let mut child = command
            .spawn()
            .map_err(|_| unavailable("The engine bridge cannot be started."))?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let connection = Arc::new(Self {
            stdin: tokio::sync::Mutex::new(stdin),
            waiters: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            alive: AtomicBool::new(true),
            child: Mutex::new(Some(child)),
        });
        tokio::spawn(read_replies(connection.clone(), stdout));
        Ok(connection)
    }

    fn alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn die(&self) {
        self.alive.store(false, Ordering::SeqCst);
        // Dropping the waiters wakes every caller with an error.
        self.waiters.lock().expect("waiters").clear();
        if let Some(mut child) = self.child.lock().expect("child").take() {
            let _ = child.start_kill();
        }
    }

    async fn write(&self, id: u64, body: BridgeCommand) -> PortResult<()> {
        let frame = BridgeFrame {
            version: BridgeVersion,
            request_id: PositiveInt::new(id).map_err(|_| unavailable("Engine request IDs ran out."))?,
            body,
        }
        .encode()
        .map_err(|_| {
            ErrorEnvelope::new(ErrorCode::InvalidArgument, "The engine request is too large.")
                .expect("static")
        })?;
        let mut stdin = self.stdin.lock().await;
        let written = async {
            stdin.write_all(&frame).await?;
            stdin.flush().await
        }
        .await;
        written.map_err(|_| {
            self.die();
            unavailable("The engine bridge stopped.")
        })
    }

    fn register(&self, waiter: Waiter) -> PortResult<u64> {
        if !self.alive() {
            return Err(unavailable("The engine bridge stopped."));
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.waiters.lock().expect("waiters").insert(id, waiter);
        Ok(id)
    }

    async fn request(&self, body: BridgeCommand) -> PortResult<BridgeReply> {
        let (tx, rx) = oneshot::channel();
        let id = self.register(Waiter::Reply(tx))?;
        self.write(id, body).await?;
        match tokio::time::timeout(REPLY_TIMEOUT, rx).await {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(_)) => Err(unavailable("The engine bridge stopped.")),
            Err(_) => {
                self.waiters.lock().expect("waiters").remove(&id);
                Err(unavailable("The engine bridge did not answer."))
            }
        }
    }

    /// Requests that expect an acknowledgement.
    async fn acknowledged(&self, body: BridgeCommand) -> PortResult<()> {
        match self.request(body).await? {
            BridgeReply::Ack {} => Ok(()),
            BridgeReply::Error { error } => Err(error),
            _ => {
                self.die();
                Err(contract_error("the bridge answered with the wrong reply"))
            }
        }
    }
}

/// Reads replies until the child closes its output or breaks the protocol, then fails every caller.
async fn read_replies(connection: Arc<Connection>, mut stdout: ChildStdout) {
    loop {
        let mut header = [0; 4];
        if stdout.read_exact(&mut header).await.is_err() {
            break;
        }
        let Ok(length) = bridge_body_length(header) else {
            break;
        };
        let mut body = vec![0; length];
        if stdout.read_exact(&mut body).await.is_err() {
            break;
        }
        let Ok(frame) = BridgeFrame::<BridgeReply>::decode(header, &body) else {
            break;
        };
        let id = frame.request_id.get();
        let mut waiters = connection.waiters.lock().expect("waiters");
        match waiters.get(&id) {
            Some(Waiter::Turn(tx)) => {
                let last = matches!(
                    frame.body,
                    BridgeReply::Error { .. }
                        | BridgeReply::Event {
                            event: EngineEvent::TurnEnd { .. },
                            ..
                        }
                );
                let _ = tx.send(frame.body);
                if last {
                    waiters.remove(&id);
                }
            }
            Some(Waiter::Reply(_)) => {
                if let Some(Waiter::Reply(tx)) = waiters.remove(&id) {
                    let _ = tx.send(frame.body);
                }
            }
            // A caller that gave up; its late answer is dropped.
            None => {}
        }
    }
    connection.die();
}

pub struct BridgeEngine {
    config: BridgeConfig,
    connection: tokio::sync::Mutex<Option<Arc<Connection>>>,
}

impl BridgeEngine {
    pub fn new(config: BridgeConfig) -> Self {
        Self {
            config,
            connection: tokio::sync::Mutex::new(None),
        }
    }

    /// The live child, started if there is none.
    async fn connection(&self) -> PortResult<Arc<Connection>> {
        let mut slot = self.connection.lock().await;
        if let Some(c) = slot.as_ref()
            && c.alive()
        {
            return Ok(c.clone());
        }
        let c = Connection::spawn(&self.config)?;
        *slot = Some(c.clone());
        Ok(c)
    }

    /// Stops the bridge process now, as a crash would. Sessions on it end; the next call starts a
    /// new process.
    pub async fn kill_bridge(&self) {
        if let Some(c) = self.connection.lock().await.as_ref() {
            c.die();
        }
    }
}

impl AgentEngine for BridgeEngine {
    fn capabilities(&self) -> BoxFuture<'_, PortResult<EngineCapabilities>> {
        Box::pin(async move {
            let c = self.connection().await?;
            match c.request(BridgeCommand::Capabilities {}).await? {
                BridgeReply::Capabilities { capabilities } => Ok(capabilities),
                BridgeReply::Error { error } => Err(error),
                _ => {
                    c.die();
                    Err(contract_error("the bridge answered with the wrong reply"))
                }
            }
        })
    }

    fn start_session(&self, spec: SessionSpec) -> BoxFuture<'_, PortResult<Box<dyn EngineSession>>> {
        Box::pin(async move {
            let c = self.connection().await?;
            let session_id = spec.session_id.clone();
            c.acknowledged(BridgeCommand::Start { spec: Box::new(spec) })
                .await?;
            Ok(Box::new(BridgeSession {
                connection: c,
                session_id,
                turn: Arc::new(Mutex::new(None)),
            }) as Box<dyn EngineSession>)
        })
    }
}

struct BridgeSession {
    connection: Arc<Connection>,
    session_id: SessionId,
    /// The turn most recently sent, for interrupts and approval answers.
    turn: Arc<Mutex<Option<TurnId>>>,
}

struct BridgeEvents {
    connection: Arc<Connection>,
    command: Option<BridgeCommand>,
    rx: Option<mpsc::UnboundedReceiver<BridgeReply>>,
    ended: bool,
}

impl EngineEventStream for BridgeEvents {
    fn next(&mut self) -> BoxFuture<'_, PortResult<Option<serde_json::Value>>> {
        Box::pin(async move {
            if self.ended {
                return Ok(None);
            }
            // The send goes out on the first read, so `send` itself stays synchronous.
            if let Some(command) = self.command.take() {
                let (tx, rx) = mpsc::unbounded_channel();
                let id = self.connection.register(Waiter::Turn(tx))?;
                self.rx = Some(rx);
                self.connection.write(id, command).await?;
            }
            let rx = self.rx.as_mut().expect("registered");
            match rx.recv().await {
                Some(BridgeReply::Event { event, .. }) => {
                    self.ended = matches!(event, EngineEvent::TurnEnd { .. });
                    serde_json::to_value(event)
                        .map(Some)
                        .map_err(|_| contract_error("invalid engine event"))
                }
                Some(BridgeReply::Error { error }) => {
                    self.ended = true;
                    Err(error)
                }
                Some(_) => {
                    self.connection.die();
                    Err(contract_error("the bridge answered a turn with the wrong reply"))
                }
                None => {
                    self.ended = true;
                    Err(unavailable("The engine bridge stopped during the turn."))
                }
            }
        })
    }
}

impl EngineSession for BridgeSession {
    fn send(&self, input: TurnInput) -> Box<dyn EngineEventStream> {
        *self.turn.lock().expect("turn") = Some(input.turn_id.clone());
        Box::new(BridgeEvents {
            connection: self.connection.clone(),
            command: Some(BridgeCommand::Send {
                session_id: self.session_id.clone(),
                input,
            }),
            rx: None,
            ended: false,
        })
    }

    fn answer_approval(&self, request_id: &str, decision: ApprovalDecision) -> BoxFuture<'_, PortResult<()>> {
        let request_id = request_id.to_owned();
        Box::pin(async move {
            let turn_id = self.turn.lock().expect("turn").clone();
            let (Some(turn_id), Ok(approval_id)) = (turn_id, NonEmpty::new(request_id)) else {
                return Err(
                    ErrorEnvelope::new(ErrorCode::NotFound, "No approval is pending.").expect("static")
                );
            };
            self.connection
                .acknowledged(BridgeCommand::Answer {
                    session_id: self.session_id.clone(),
                    turn_id,
                    approval_id,
                    decision,
                })
                .await
        })
    }

    fn interrupt(&self) -> BoxFuture<'_, PortResult<()>> {
        Box::pin(async move {
            let Some(turn_id) = self.turn.lock().expect("turn").clone() else {
                return Ok(());
            };
            self.connection
                .acknowledged(BridgeCommand::Interrupt {
                    session_id: self.session_id.clone(),
                    turn_id,
                })
                .await
        })
    }

    fn close(&self) -> BoxFuture<'_, PortResult<()>> {
        Box::pin(async move {
            if !self.connection.alive() {
                // The session died with its process; there is nothing left to close.
                return Ok(());
            }
            match self
                .connection
                .acknowledged(BridgeCommand::Close {
                    session_id: self.session_id.clone(),
                })
                .await
            {
                Err(e) if e.code() == ErrorCode::NotFound => Ok(()),
                other => other,
            }
        })
    }
}
