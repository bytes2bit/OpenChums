//! The composition root (SPEC §4.2, §15): opens and recovers the store, composes the connector host,
//! event intake, action pipeline and gateway, and shuts them down in order. Only this crate wires
//! subsystems together; each subsystem sees ports only.
use crate::{
    config::{Config, SecretStoreKind},
    ids::RandomIds,
    logging::Logger,
    notifications::Notifications,
    publish::publishing,
    skill_drafts::DraftAuthor,
    skill_lifecycle::SkillLibrary,
};
use openchums_client_api::*;
use openchums_connector_host::*;
use openchums_core::*;
use openchums_gateway::*;
use openchums_protocol::*;
use openchums_services::*;
use openchums_store::*;
use openchums_util::{SystemClock, SystemTimers, Timers};
use serde_json::json;
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

/// Written into the home while the daemon runs: the Client API's actual URL, for local clients (ADR-0027).
pub const CLIENT_API_URL_FILE: &str = "client-api.url";
/// Environment variable carrying the encrypted secret file's passphrase (§4.5).
pub const SECRETS_PASSPHRASE_ENV: &str = "OPENCHUMS_SECRETS_PASSPHRASE";
/// The daemon's version, checked against connector manifests' runtime ranges.
pub const RUNTIME_VERSION: &str = env!("CARGO_PKG_VERSION");

/// A connector served in this process instead of over MCP (ADR-0032): its tools join the runtime's tool
/// catalog and its client executes them, through the same gateway, policy and outbox as any connector
/// (INV-01). For tests and for an embedding application; production connectors are installed packages.
#[derive(Clone)]
pub struct InProcessConnector {
    /// The tool namespace; neither `chum` nor an installed connector's name.
    pub namespace: String,
    /// Its tools, each named `<namespace>.<tool>`.
    pub tools: Vec<ToolDescriptor>,
    pub client: Arc<dyn ConnectorClient>,
}

/// What a daemon needs to start. Everything except the home has a production default.
pub struct DaemonOptions {
    pub home: PathBuf,
    /// Shipped connector packages, installed as `builtin` (ADR-0020); overrides `[connectors] builtin_dir`.
    pub builtin_connectors: Option<PathBuf>,
    /// The encrypted secret file's passphrase, when that store is used.
    pub secrets_passphrase: Option<String>,
    /// `PATH` for stdio connectors; by default the daemon's own directory, then its `PATH`.
    pub connector_path: Option<OsString>,
    pub clock: Option<Arc<dyn Clock>>,
    pub timers: Option<Arc<dyn Timers>>,
    pub ids: Option<Arc<dyn IdGen>>,
    /// Where log lines go; standard error by default.
    pub log_sink: Option<Box<dyn Write + Send>>,
    /// The agent engine sessions run on; when None, `[engine] bridge` names one. Without either the daemon
    /// creates and schedules tasks but starts no session.
    pub engine: Option<Arc<dyn AgentEngine>>,
    /// Connectors served in this process (ADR-0032); none in production.
    pub in_process_connectors: Vec<InProcessConnector>,
    /// Extra arguments for the configured bridge, such as a test's synthetic transport; none in
    /// production.
    pub bridge_args: Vec<OsString>,
}

impl DaemonOptions {
    pub fn new(home: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            builtin_connectors: None,
            secrets_passphrase: None,
            connector_path: None,
            clock: None,
            timers: None,
            ids: None,
            log_sink: None,
            engine: None,
            in_process_connectors: vec![],
            bridge_args: vec![],
        }
    }
}

fn check_in_process(all: &[InProcessConnector]) -> Result<(), StartError> {
    let bad = |m: String| Err(StartError::new(StartErrorKind::Config, m));
    let mut seen = std::collections::BTreeSet::new();
    for c in all {
        if c.namespace == RUNTIME_TOOL_NAMESPACE || c.namespace.is_empty() || !seen.insert(&c.namespace) {
            return bad(format!(
                "In-process connector namespace {:?} is reserved or repeated.",
                c.namespace
            ));
        }
        if let Some(t) = c.tools.iter().find(|t| tool_namespace(&t.name) != c.namespace) {
            return bad(format!("Tool {} is outside namespace {}.", t.name, c.namespace));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartErrorKind {
    /// `config.toml` or the command line is invalid.
    Config,
    /// Another daemon holds this home (§13: one authoritative host).
    Locked,
    /// The secret store cannot be opened.
    Secrets,
    /// The home or database cannot be prepared.
    Store,
    /// The Client API cannot listen on its configured address.
    Listen,
}

/// Why the daemon did not start, in plain language.
#[derive(Clone, Debug)]
pub struct StartError {
    pub kind: StartErrorKind,
    pub message: String,
}

impl StartError {
    fn new(kind: StartErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: openchums_util::redact(&message.into()),
        }
    }
    /// The process exit code `openchumsd` uses for this failure.
    pub fn exit_code(&self) -> i32 {
        match self.kind {
            StartErrorKind::Config | StartErrorKind::Secrets => 2,
            StartErrorKind::Locked => 3,
            StartErrorKind::Store | StartErrorKind::Listen => 1,
        }
    }
}

fn store(e: ErrorEnvelope) -> StartError {
    StartError::new(StartErrorKind::Store, e.message())
}

fn runtime_actor() -> AuditActor {
    AuditActor {
        kind: AuditActorKind::Runtime,
        id: None,
    }
}

/// The pipeline's view of runtime controls (§10.2): pause, Chums, skill status, deny rules, scope.
pub struct DaemonControl {
    paused: AtomicBool,
    repos: Repositories,
}

impl DaemonControl {
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::SeqCst);
    }
}

impl PipelineControl for DaemonControl {
    fn runtime_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }
    fn chum(&self, id: &ChumId) -> PortResult<Option<Chum>> {
        self.repos.chums.get(id)
    }
    /// The status of the skill version the task is pinned to; unskilled work has none.
    fn skill_status(&self, id: Option<&TaskId>) -> Option<SkillStatus> {
        let task = self.repos.tasks.get(id?).ok()??;
        let pin = task.skill_pin?;
        self.repos
            .skills
            .get(&task.chum_id, pin.name.as_str(), pin.version.get())
            .ok()?
            .map(|s| s.status)
    }
    /// A task pinned to a skill with a script that has no successful run of it in the audit log yet
    /// (S-102i). An unknown task is held (fail closed).
    fn awaits_skill_run(&self, id: &TaskId) -> PortResult<bool> {
        let Some(task) = self.repos.tasks.get(id)? else {
            return Ok(true);
        };
        let Some(pin) = &task.skill_pin else {
            return Ok(false);
        };
        let pinned = self
            .repos
            .skills
            .get(&task.chum_id, pin.name.as_str(), pin.version.get())?;
        let succeeded = self
            .repos
            .audit
            .list(Some(&AuditFilter {
                what: Some("skill.ran".into()),
                since: Some(task.created_at),
            }))?
            .iter()
            .any(|e| e.refs.get("task").is_some_and(|t| t.as_str() == id.as_str()));
        Ok(awaits_skill_run(&task, pinned.as_ref(), succeeded))
    }
    /// No deny rules are configured until the Client API manages them (M2).
    fn deny_rules(&self, _: &ChumId) -> Vec<DenyRule> {
        vec![]
    }
    /// Accounts are those the namespace's connector holds; destinations are not narrowed here.
    fn scope(&self, _: &ChumId, namespace: &str) -> AuthorizedScope {
        let accounts = self
            .repos
            .connectors
            .list()
            .ok()
            .and_then(|all| {
                all.into_iter()
                    .find(|c| c.connector.as_str() == namespace && c.state != ConnectorState::Removed)
            })
            .map(|c| c.account_refs);
        AuthorizedScope {
            accounts,
            destinations: None,
        }
    }
}

/// Shared tool selection for task admission and gateway discovery and dispatch (§4.4, §9.6).
struct SessionTools {
    repos: Repositories,
    connectors: Arc<ConnectorRuntime>,
    in_process: Arc<Vec<InProcessConnector>>,
    control: Arc<DaemonControl>,
}

impl SessionTools {
    fn skill(&self, task: &Task) -> PortResult<Option<SkillVersion>> {
        let Some(pin) = &task.skill_pin else {
            return Ok(None);
        };
        let skill = self
            .repos
            .skills
            .get(&task.chum_id, pin.name.as_str(), pin.version.get())?;
        if skill.is_none() {
            return Err(ErrorEnvelope::blocked(
                BlockedReason::SkillVerificationRequired,
                format!(
                    "The pinned skill {}@{} is unavailable.",
                    pin.name,
                    pin.version.get()
                ),
            )
            .expect("non-empty message"));
        }
        Ok(skill)
    }

    fn permitted(&self, session: &GatewaySession) -> PortResult<Vec<ToolDescriptor>> {
        if session.kind == SessionKind::Learning
            && self
                .repos
                .sessions
                .get(&session.session_id)?
                .is_some_and(|s| s.state != SessionState::Active)
        {
            return Ok(vec![]);
        }
        let task = if let Some(id) = &session.task_id {
            let Some(task) = self.repos.tasks.get(id)?.filter(|t| t.chum_id == session.chum_id) else {
                return Ok(vec![]);
            };
            Some(task)
        } else {
            None
        };
        let skill = task.as_ref().map(|t| self.skill(t)).transpose()?.flatten();
        self.select(&session.chum_id, session.kind, task.as_ref(), skill.as_ref())
    }

    fn select(
        &self,
        chum: &ChumId,
        kind: SessionKind,
        task: Option<&Task>,
        skill: Option<&SkillVersion>,
    ) -> PortResult<Vec<ToolDescriptor>> {
        let mut tools = openchums_gateway::runtime_tools();
        tools.extend(self.in_process.iter().flat_map(|c| c.tools.clone()));
        tools.extend(self.connectors.tools());
        tools.retain(|tool| {
            if kind == SessionKind::Learning {
                return tool.effect == Some(EffectClass::Read)
                    || (tool.effect == Some(EffectClass::Internal) && is_runtime_tool(&tool.name));
            }
            !matches!(
                tool.name.as_str(),
                "chum.skill.draft" | "chum.skill.preview" | "chum.skill.read_draft"
            )
        });
        if task.is_some_and(is_briefing) {
            tools.retain(|tool| tool.effect == Some(EffectClass::Read));
        }
        // Destinations and resources are checked with the actual arguments in the action pipeline.
        tools.retain(|tool| {
            tool.account.as_ref().is_none_or(|account| {
                matches!(
                    check_scope(
                        &ScopeRequest {
                            account: Some(account.clone()),
                            destination: None
                        },
                        &self.control.scope(chum, tool_namespace(&tool.name)),
                    ),
                    ScopeCheck::Allowed
                )
            })
        });
        permitted_tools(
            &tools,
            skill.map(|s| s.meta.needed_tools.as_slice()),
            &self.control.deny_rules(chum),
        )
        .map_err(|message| ErrorEnvelope::new(ErrorCode::Internal, message).expect("non-empty message"))
    }

    fn check_task(&self, task: &Task) -> PortResult<()> {
        let Some(skill) = self.skill(task)? else {
            return Ok(());
        };
        let tools = self.select(
            &task.chum_id,
            session_kind_for_task(task),
            Some(task),
            Some(&skill),
        )?;
        let missing: BTreeSet<_> = skill
            .meta
            .needed_tools
            .iter()
            .filter(|name| !tools.iter().any(|tool| &tool.name == *name))
            .map(ToolName::as_str)
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        Err(ErrorEnvelope::blocked(
            BlockedReason::ConnectorUnavailable,
            format!(
                "{}@{} requires tools that are unavailable: {}. Check that the connectors are connected and the tools are enabled and permitted.",
                skill.name,
                skill.version.get(),
                missing.into_iter().collect::<Vec<_>>().join(", "),
            ),
        )
        .expect("non-empty message"))
    }
}

/// A running daemon.
pub struct Daemon {
    pub home: HomeLayout,
    pub config: Config,
    pub db: Database,
    pub repos: Repositories,
    pub clock: Arc<dyn Clock>,
    pub ids: Arc<dyn IdGen>,
    pub timers: Arc<dyn Timers>,
    pub log: Arc<Logger>,
    pub secrets: Arc<dyn SecretStore>,
    pub connector_host: Arc<ConnectorHost>,
    pub connectors: Arc<ConnectorRuntime>,
    pub events: Arc<EventIntake>,
    pub router: Arc<EventRouter>,
    pub scheduler: Arc<Scheduler>,
    pub housekeeping: Arc<Housekeeping>,
    /// Present when an engine is configured.
    pub sessions: Option<Arc<SessionManager>>,
    /// Runs pinned skills and checks fixture cases; present when an engine is configured (ADR-0053,
    /// ADR-0054).
    pub skill_runner: Option<Arc<SkillRunner>>,
    pub coordinator: Arc<Coordinator>,
    pub conversations: Arc<Conversations>,
    pub control: Arc<DaemonControl>,
    pub pipeline: Arc<ActionPipeline>,
    pub gateway: Arc<Gateway>,
    /// The per-Chum change feed every client-visible change is published on (§12.2).
    pub feed: Arc<ChangeFeed>,
    /// Paired clients (§12.1).
    pub clients: Arc<ClientRegistry>,
    pub client_api: Arc<ClientApi>,
    notifications: Option<Notifications>,
    _lock: File,
}

/// The file `openchums init` keeps the first client's token in, readable by the owner only (ADR-0031).
pub const CLI_TOKEN_FILE: &str = "cli-token";

/// Pair a client with local access to the home (`openchums init`, ADR-0027): prepare the home and its
/// store, then pair. Works whether or not a daemon runs for the home. Returns the client and its token,
/// which is shown once and stored nowhere by the runtime (only its SHA-256).
pub fn pair_local(home: &Path, name: &str) -> Result<(ClientInfo, String), StartError> {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let ids: Arc<dyn IdGen> = Arc::new(RandomIds::new(clock.clone()));
    let home = init_home(home).map_err(store)?;
    Config::load(&home.config).map_err(|e| StartError::new(StartErrorKind::Config, e.0))?;
    let db = Database::open(&home.database).map_err(store)?;
    migrate(&db, &migrations(), clock.as_ref()).map_err(store)?;
    let repos = repositories(&db, &home, ids.clone());
    let registry = ClientRegistry::new(ClientRegistryDeps {
        tx: Arc::new(db.clone()),
        clients: repos.clients.clone(),
        audit: repos.audit.clone(),
        ids,
        clock,
    });
    let (record, token) = registry.pair(name, &runtime_actor()).map_err(store)?;
    Ok((ClientInfo::from(&record), token))
}

/// Create the local CLI credential exclusively under the paired home.
pub fn create_cli_token_file(path: &Path) -> std::io::Result<File> {
    openchums_util::private_fs::create_file(path, 0o600)
}

pub fn read_cli_token(path: &Path) -> std::io::Result<String> {
    openchums_util::private_fs::read_private_string(path)
}

/// The shipped connector packages in `dir`: each subdirectory holding `connector.json`, or a
/// `package/connector.json` as in this repository's `connectors/<name>/package`.
pub fn builtin_packages(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter_map(|d| {
                    if d.join(MANIFEST_FILE_NAME).is_file() {
                        Some(d)
                    } else if d.join("package").join(MANIFEST_FILE_NAME).is_file() {
                        Some(d.join("package"))
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

fn default_builtin_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.join("../share/openchums/connectors");
    dir.is_dir().then_some(dir)
}

fn default_connector_path() -> Option<OsString> {
    let exe_dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    let mut dirs = vec![exe_dir];
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    std::env::join_paths(dirs).ok()
}

impl Daemon {
    /// Boot: prepare the home, take its lock, read the configuration, open, migrate and recover the store,
    /// open the secret store, compose the connector host and runtime (with builtin packages and the event
    /// intake), the action pipeline and the gateway, and start enabled connectors.
    pub async fn start(o: DaemonOptions) -> Result<Daemon, StartError> {
        let clock: Arc<dyn Clock> = o.clock.unwrap_or_else(|| Arc::new(SystemClock));
        let timers: Arc<dyn Timers> = o
            .timers
            .unwrap_or_else(|| Arc::new(SystemTimers::new(clock.clone())));
        let ids: Arc<dyn IdGen> = o.ids.unwrap_or_else(|| Arc::new(RandomIds::new(clock.clone())));
        let home = init_home(&o.home).map_err(store)?;
        let lock = File::create(home.root.join("openchumsd.lock"))
            .map_err(|_| StartError::new(StartErrorKind::Store, "The home's lock file cannot be created."))?;
        if lock.try_lock().is_err() {
            return Err(StartError::new(
                StartErrorKind::Locked,
                format!(
                    "Another openchumsd is already running for {}.",
                    home.root.display()
                ),
            ));
        }
        let config = Config::load(&home.config).map_err(|e| StartError::new(StartErrorKind::Config, e.0))?;
        let sink = o.log_sink.unwrap_or_else(|| Box::new(std::io::stderr()));
        let supplied_engine = o.engine;
        check_in_process(&o.in_process_connectors)?;
        let in_process = Arc::new(o.in_process_connectors);
        let log = Arc::new(Logger::new(config.runtime.log_level, clock.clone(), sink));
        log.info(
            "daemon.starting",
            json!({"home": home.root.display().to_string(), "version": RUNTIME_VERSION, "pid": std::process::id()}),
        );

        let db = Database::open(&home.database).map_err(store)?;
        let applied = migrate(&db, &migrations(), clock.as_ref()).map_err(store)?;
        let recovered = recover_on_open(&db, clock.as_ref()).map_err(store)?;
        log.info(
            "store.recovered",
            json!({
                "migrationsApplied": applied.len(),
                "actionsInDoubt": recovered.in_doubt.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
                "leasesReleased": recovered.released_leases.len(),
            }),
        );
        let raw = repositories(&db, &home, ids.clone());
        // Every client-visible change reaches the per-Chum stream with the change (§12.2, ADR-0027).
        let feed = ChangeFeed::new(raw.stream.clone(), clock.clone());
        let repos = publishing(raw, feed.clone());

        let (secrets, secrets_kind) = open_secrets(&home, &config, o.secrets_passphrase.as_deref(), &log)?;
        // A test or embedder may supply an engine; otherwise the configured bridge is the engine
        // (ADR-0039, ADR-0041), with its state in the home's harness folder and its credentials in
        // the secret store.
        let engine = supplied_engine.or_else(|| {
            config.engine.bridge.clone().map(|program| {
                Arc::new(openchums_engine::BridgeEngine::new(
                    openchums_engine::BridgeConfig {
                        program,
                        extra_args: o.bridge_args.clone(),
                        state_dir: home.engine_state.clone(),
                        models: config.models.configured(),
                        secrets: Some(secrets.clone()),
                    },
                )) as Arc<dyn AgentEngine>
            })
        });

        let connector_host = Arc::new(ConnectorHost::new(ConnectorHostDeps {
            clock: clock.clone(),
            ids: ids.clone(),
            tx: Arc::new(db.clone()),
            connectors: repos.connectors.clone(),
            grants: repos.grants.clone(),
            secrets: secrets.clone(),
            audit: repos.audit.clone(),
            packages: home.connectors.clone(),
            runtime_version: SemVer::new(RUNTIME_VERSION).expect("crate version is SemVer"),
        }));
        revalidate_installed(&connector_host, &log);
        let builtin_dir = o
            .builtin_connectors
            .or_else(|| config.connectors.builtin_dir.clone())
            .or_else(default_builtin_dir);
        if let Some(dir) = &builtin_dir {
            install_builtins(&connector_host, dir, &log);
        }

        let router = Arc::new(EventRouter::new(EventRouterDeps {
            tx: Arc::new(db.clone()),
            triggers: repos.triggers.clone(),
            events: repos.events.clone(),
            tasks: repos.tasks.clone(),
            artifacts: repos.artifacts.clone(),
            ids: ids.clone(),
            clock: clock.clone(),
        }));
        let events = EventIntake::start(EventIntakeDeps {
            sink: router.clone(),
            ids: ids.clone(),
            clock: clock.clone(),
        })
        .await
        .map_err(store)?;
        let mut cdeps = ConnectorRuntimeDeps::new(connector_host.clone(), clock.clone(), timers.clone());
        cdeps.path = o.connector_path.or_else(default_connector_path);
        cdeps.events = Some(events.clone());
        cdeps.poll_interval_ms = (config.connectors.poll_interval_seconds as i64).saturating_mul(1000);
        let connectors = ConnectorRuntime::new(cdeps);

        let control = Arc::new(DaemonControl {
            paused: AtomicBool::new(false),
            repos: repos.clone(),
        });
        let taint = TaintTracker {
            clock: clock.clone(),
            ids: ids.clone(),
            tx: Arc::new(db.clone()),
            sessions: repos.sessions.clone(),
            audit: repos.audit.clone(),
        };
        let messages = repos.messages.clone();
        let skill_runs = Arc::new(LateSkillRuns::default());
        // A conversation starts attended skill tasks; the coordinator, composed later, runs them (ADR-0055).
        let coordinator_slot: Arc<std::sync::OnceLock<std::sync::Weak<Coordinator>>> = Arc::default();
        let slot = coordinator_slot.clone();
        // The user messages each conversation turn answers, for the tasks those turns start (S-102b).
        let turn_messages = TurnMessages::new();
        let task_starts: Arc<dyn TaskStarts> = TaskStarter::new(TaskStarterDeps {
            tx: Arc::new(db.clone()),
            sessions: repos.sessions.clone(),
            tasks: repos.tasks.clone(),
            skills: repos.skills.clone(),
            audit: repos.audit.clone(),
            ids: ids.clone(),
            clock: clock.clone(),
            turn_messages: turn_messages.clone(),
            wake: Arc::new(move || {
                if let Some(c) = slot.get().and_then(std::sync::Weak::upgrade) {
                    let _ = c.tick();
                }
            }),
        });
        let draft_author = Arc::new(DraftAuthor {
            db: db.clone(),
            repos: repos.clone(),
            clock: clock.clone(),
        });
        let runtime_tools = RuntimeToolsDeps {
            clock: clock.clone(),
            ids: ids.clone(),
            tx: Arc::new(db.clone()),
            tasks: repos.tasks.clone(),
            leases: repos.leases.clone(),
            actions: repos.actions.clone(),
            memories: repos.memories.clone(),
            artifacts: repos.artifacts.clone(),
            messages: repos.messages.clone(),
            alerts: repos.alerts.clone(),
            taint: taint.clone(),
            is_user_message: Arc::new(move |chum, id| {
                messages
                    .list_by_chum(chum, None, None)
                    .map(|all| {
                        all.iter()
                            .any(|m| m.id.as_str() == id && m.role == MessageRole::User)
                    })
                    .unwrap_or(false)
            }),
            notifier: None,
            skill_runs: Some(skill_runs.clone()),
            skill_drafts: Some(draft_author.clone()),
            task_starts: Some(task_starts),
        };
        let live = connectors.clone();
        let served = in_process.clone();
        let pipeline = Arc::new(ActionPipeline::new(ActionPipelineDeps {
            clock: clock.clone(),
            ids: ids.clone(),
            tx: Arc::new(db.clone()),
            actions: repos.actions.clone(),
            grants: repos.grants.clone(),
            alerts: repos.alerts.clone(),
            audit: repos.audit.clone(),
            artifacts: repos.artifacts.clone(),
            control: control.clone(),
            taint,
            // `chum.*` is served by the runtime; every other namespace by its live connector (INV-01).
            executor: Arc::new(move |ns, session| {
                if ns == RUNTIME_TOOL_NAMESPACE {
                    Some(runtime_tool_client(runtime_tools.clone(), session.clone()))
                } else if let Some(c) = served.iter().find(|c| c.namespace == ns) {
                    Some(c.client.clone())
                } else {
                    live.client(ns)
                }
            }),
            observe_effect: None,
            notifier: None,
            approval_ttl_ms: None,
            approval_wait_ms: None,
            timers: Some(timers.clone()),
        }));
        let session_tools = Arc::new(SessionTools {
            repos: repos.clone(),
            connectors: connectors.clone(),
            in_process,
            control: control.clone(),
        });
        let listed = session_tools.clone();
        let dispatched = pipeline.clone();
        let gateway = Gateway::start(GatewayOptions::new(
            Arc::new(move |session| listed.permitted(session).unwrap_or_default()),
            Arc::new(move |call| {
                let p = dispatched.clone();
                Box::pin(async move { p.handle(call).await })
            }),
        ))
        .await
        .map(Arc::new)
        .map_err(store)?;

        connectors.boot().await.map_err(store)?;

        // Sessions run on the configured engine, each with its own workspace and gateway token (§7.1).
        // The installation's identifier (created with the secret store) scopes cache keys (ADR-0051).
        let installation_id = installation_id(&home)?;
        let health_engine = engine.clone();
        // Worker runs are answered by the policy table and audited (ADR-0052).
        let workers = WorkerGate::new(WorkerGateDeps {
            chums: repos.chums.clone(),
            sessions: repos.sessions.clone(),
            audit: repos.audit.clone(),
            ids: ids.clone(),
            clock: clock.clone(),
            runtime_paused: Some({
                let control = control.clone();
                Arc::new(move || control.runtime_paused())
            }),
            runs_per_task: Some(DEFAULT_WORKER_RUNS_PER_TASK),
        });
        let sessions = engine.map(|engine| {
            SessionManager::new(SessionManagerDeps {
                tx: Arc::new(db.clone()),
                sessions: repos.sessions.clone(),
                tasks: repos.tasks.clone(),
                chums: repos.chums.clone(),
                responsibilities: repos.responsibilities.clone(),
                messages: repos.messages.clone(),
                skills: repos.skills.clone(),
                memories: repos.memories.clone(),
                engine,
                host: Arc::new(GatewaySessionHost {
                    home: home.clone(),
                    gateway: gateway.clone(),
                }),
                ids: ids.clone(),
                clock: clock.clone(),
                routing: routing_config(&config),
                routes: repos.routing.clone(),
                limits: DEFAULT_CONTINUATION_LIMITS,
                budgets: DEFAULT_CONTEXT_BUDGETS,
                installation_id: installation_id.clone(),
                workers: Some(workers.clone()),
            })
        });

        // Pinned skills run as sandboxed worker steps the policy table allowed (ADR-0053).
        let skill_runner = sessions.as_ref().map(|manager| {
            let runner = SkillRunner::new(SkillRunnerDeps {
                tx: Arc::new(db.clone()),
                sessions: repos.sessions.clone(),
                tasks: repos.tasks.clone(),
                leases: repos.leases.clone(),
                skills: repos.skills.clone(),
                artifacts: repos.artifacts.clone(),
                audit: repos.audit.clone(),
                ids: ids.clone(),
                clock: clock.clone(),
                manager: manager.clone(),
                gate: workers.clone(),
            });
            let _ = skill_runs.0.set(Arc::downgrade(&runner));
            runner
        });

        // Tasks run in task sessions within the concurrency limits, once their leases are held (§6).
        let runtime = tokio::runtime::Handle::current();
        let coordinator_log = log.clone();
        let coordinator = Coordinator::new(CoordinatorDeps {
            triggers: repos.triggers.clone(),
            skills: repos.skills.clone(),
            alerts: repos.alerts.clone(),
            tx: Arc::new(db.clone()),
            tasks: repos.tasks.clone(),
            chums: repos.chums.clone(),
            sessions: repos.sessions.clone(),
            leases: repos.leases.clone(),
            usage: repos.usage.clone(),
            actions: repos.actions.clone(),
            messages: repos.messages.clone(),
            artifacts: repos.artifacts.clone(),
            audit: repos.audit.clone(),
            ids: ids.clone(),
            manager: sessions.clone(),
            clock: clock.clone(),
            timers: timers.clone(),
            spawn: Arc::new(move |f| {
                runtime.spawn(f);
            }),
            limits: DEFAULT_COORDINATOR_LIMITS,
            observer: Some(Arc::new(move |e: &CoordinatorEvent| {
                log_coordinator(&coordinator_log, e)
            })),
            task_preflight: Some(Arc::new(move |task| session_tools.check_task(task))),
            runtime_paused: Some({
                let control = control.clone();
                Arc::new(move || control.runtime_paused())
            }),
        });
        let _ = coordinator_slot.set(Arc::downgrade(&coordinator));

        // Schedule and deadline triggers become tasks in plain code (§6.2, INV-15).
        let scheduler_log = log.clone();
        let kick = Arc::downgrade(&coordinator);
        let scheduler = Scheduler::new(SchedulerDeps {
            tx: Arc::new(db.clone()),
            triggers: repos.triggers.clone(),
            tasks: repos.tasks.clone(),
            chums: repos.chums.clone(),
            ids: ids.clone(),
            clock: clock.clone(),
            timers: timers.clone(),
            observer: Some(Arc::new(move |r: &TickReport| {
                log_tick(&scheduler_log, r);
                if !r.created.is_empty()
                    && let Some(c) = kick.upgrade()
                {
                    let _ = c.tick();
                }
            })),
        });
        let notifications = config
            .connectors
            .notification
            .clone()
            .map(|connector| {
                Notifications::start(
                    feed.clone(),
                    repos.chums.clone(),
                    connectors.notifier(connector),
                    log.clone(),
                )
            })
            .transpose()
            .map_err(store)?;
        // Actions whose outcome is unknown are reconciled before any task runs again (§10.6, INV-08).
        match pipeline.reconcile_in_doubt().await {
            Ok(settled) if !settled.is_empty() => log.info(
                "actions.reconciled",
                json!({"actions": settled.iter().map(|a| json!({"action": a.id, "state": a.state})).collect::<Vec<_>>()}),
            ),
            Ok(_) => {}
            Err(e) => log.warn("actions.reconcile_failed", json!({"message": e.message()})),
        }
        scheduler.start().map_err(store)?;
        coordinator.start().map_err(store)?;

        // Memory consolidation tasks and transcript retention, in plain code (§8.2, §15.4, ADR-0050).
        let housekeeping_log = log.clone();
        let kick = Arc::downgrade(&coordinator);
        let housekeeping = Housekeeping::new(HousekeepingDeps {
            tx: Arc::new(db.clone()),
            chums: repos.chums.clone(),
            tasks: repos.tasks.clone(),
            sessions: repos.sessions.clone(),
            messages: repos.messages.clone(),
            memories: repos.memories.clone(),
            audit: repos.audit.clone(),
            ids: ids.clone(),
            clock: clock.clone(),
            timers: timers.clone(),
            retention_ms: TRANSCRIPT_RETENTION_MS,
            observer: Some(Arc::new(move |r: &HousekeepingReport| {
                housekeeping_log.info(
                    "housekeeping.done",
                    json!({
                        "maintenanceTasks": r.maintenance,
                        "transcriptsDeleted": r.transcripts.iter()
                            .map(|(s, n)| json!({"session": s, "messages": n})).collect::<Vec<_>>(),
                    }),
                );
                if !r.maintenance.is_empty()
                    && let Some(c) = kick.upgrade()
                {
                    let _ = c.tick();
                }
            })),
        });
        housekeeping.start().map_err(store)?;

        // The user's messages are routed by rules to the foreground session (§7.3, ADR-0028).
        let runtime = tokio::runtime::Handle::current();
        let wake = Arc::downgrade(&coordinator);
        let conversations = Conversations::new(ConversationDeps {
            revisions: Some(draft_author),
            tx: Arc::new(db.clone()),
            chums: repos.chums.clone(),
            briefing_chums: config.runtime.briefing_chums.iter().cloned().collect(),
            tasks: repos.tasks.clone(),
            sessions: repos.sessions.clone(),
            messages: repos.messages.clone(),
            memories: repos.memories.clone(),
            usage: repos.usage.clone(),
            audit: repos.audit.clone(),
            manager: sessions.clone(),
            ids: ids.clone(),
            clock: clock.clone(),
            spawn: Arc::new(move |f| {
                runtime.spawn(f);
            }),
            wake: Arc::new(move || {
                if let Some(c) = wake.upgrade() {
                    let _ = c.tick();
                }
            }),
            turn_messages,
        });

        // Clients reach the runtime last, once everything they can call is composed (§12, ADR-0027).
        let clients = ClientRegistry::new(ClientRegistryDeps {
            tx: Arc::new(db.clone()),
            clients: repos.clients.clone(),
            audit: repos.audit.clone(),
            ids: ids.clone(),
            clock: clock.clone(),
        });
        let listen = config.listen_addr();
        if !listen.ip().is_loopback() {
            log.warn(
                "client_api.not_loopback",
                json!({"listen": listen.to_string(), "note": "reachable beyond this machine; use a private network or your own TLS proxy"}),
            );
        }
        let client_api = ClientApi::start(ClientApiOptions {
            listen,
            allowed_hosts: config.runtime.allowed_hosts.clone(),
            deps: ClientApiDeps {
                registry: clients.clone(),
                feed: feed.clone(),
                chums: repos.chums.clone(),
            },
            methods: client_methods_table(
                WorkDeps {
                    tx: Arc::new(db.clone()),
                    chums: repos.chums.clone(),
                    tasks: repos.tasks.clone(),
                    sessions: repos.sessions.clone(),
                    leases: repos.leases.clone(),
                    actions: repos.actions.clone(),
                    alerts: repos.alerts.clone(),
                    routing: repos.routing.clone(),
                    usage: repos.usage.clone(),
                    audit: repos.audit.clone(),
                    ids: ids.clone(),
                    clock: clock.clone(),
                    feed: feed.clone(),
                    control: Arc::new(RuntimeHandle {
                        control: control.clone(),
                        engine: health_engine,
                        models: config.models.clone(),
                        connectors: connector_host.clone(),
                        db: db.clone(),
                        home: home.clone(),
                        clock: clock.clone(),
                        audit: repos.audit.clone(),
                        coordinator: Arc::downgrade(&coordinator),
                        secrets_kind,
                    }),
                    action_control: Arc::new(PipelineDecisions(pipeline.clone())),
                },
                conversations.clone(),
                &repos,
                Arc::new(DaemonConnectors {
                    host: connector_host.clone(),
                    runtime: connectors.clone(),
                }),
                Arc::new(SkillLibrary {
                    db: db.clone(),
                    repos: repos.clone(),
                    clock: clock.clone(),
                    ids: ids.clone(),
                    runner: skill_runner.clone(),
                    conversations: conversations.clone(),
                }),
            ),
        })
        .await
        .map(Arc::new)
        .map_err(|e| StartError::new(StartErrorKind::Listen, e.message()))?;
        let _ = std::fs::write(home.root.join(CLIENT_API_URL_FILE), client_api.url());
        let daemon = Daemon {
            home,
            config,
            db,
            repos,
            clock,
            ids,
            timers,
            log,
            secrets,
            connector_host,
            connectors,
            events,
            router,
            scheduler,
            housekeeping,
            sessions,
            skill_runner,
            coordinator,
            conversations,
            control,
            pipeline,
            gateway,
            feed,
            clients,
            client_api,
            notifications,
            _lock: lock,
        };
        daemon.log.info(
            "daemon.ready",
            json!({
                "gateway": daemon.gateway.url(),
                "clientApi": daemon.client_api.url(),
                "events": daemon.events.url(),
                "connectors": daemon.connector_host.list().map(|all| all.iter().map(|c| json!({
                    "id": c.connector.as_str(), "version": c.version.as_str(),
                    "trust": c.trust_tier, "state": c.state
                })).collect::<Vec<_>>()).unwrap_or_default(),
            }),
        );
        Ok(daemon)
    }

    /// Graceful shutdown: stop the scheduler and the coordinator so no task is created or started, stop
    /// engine sessions (their records stay as they are), stop the gateway so no session can start new
    /// calls, stop every connector without changing its record, stop the event endpoint, then release the
    /// store and the home lock.
    /// Durable state needs no flushing: every change was committed when it was made (INV-07).
    pub async fn shutdown(mut self) {
        self.log.info("daemon.stopping", json!({}));
        // Clients first: no request starts work while the rest stops.
        self.client_api.stop().await;
        let _ = std::fs::remove_file(self.home.root.join(CLIENT_API_URL_FILE));
        self.scheduler.stop();
        self.housekeeping.stop();
        self.coordinator.stop();
        if let Some(sessions) = &self.sessions {
            sessions.shutdown().await;
        }
        self.gateway.stop().await;
        if let Some(notifications) = self.notifications.take() {
            notifications.stop().await;
        }
        self.connectors.shutdown();
        self.events.stop();
        let log = self.log.clone();
        drop(self);
        log.info("daemon.stopped", json!({}));
    }
}

/// The configured model roles at the effort policy of ADR-0037 (§7.5, D-34).
fn routing_config(config: &Config) -> RoutingConfig {
    routing_for(&config.models)
}

fn routing_for(models: &crate::config::ModelsSection) -> RoutingConfig {
    let mut routing = RoutingConfig::default();
    routing.base.model_id = models.base.clone();
    routing.specialist_code.model_id = models.specialist_code.clone();
    routing.specialist_analysis.model_id = models.specialist_analysis.clone();
    routing
}

/// The daemon owns the runner. The gateway keeps a weak reference because the runner uses the
/// session manager, which in turn owns the gateway.
#[derive(Default)]
struct LateSkillRuns(std::sync::OnceLock<std::sync::Weak<SkillRunner>>);

impl SkillRuns for LateSkillRuns {
    fn try_draft(
        &self,
        session: &SessionId,
        pin: SkillPin,
    ) -> BoxFuture<'_, PortResult<Result<Vec<FixtureCaseOutcome>, String>>> {
        let runner = self.0.get().and_then(std::sync::Weak::upgrade);
        let session = session.clone();
        Box::pin(async move {
            match runner {
                Some(runner) => runner.try_draft(&session, pin).await,
                None => Ok(Err("Draft checks are unavailable.".into())),
            }
        })
    }

    fn run(
        &self,
        session: &SessionId,
        request: SkillRunRequest,
    ) -> BoxFuture<'_, PortResult<SkillRunOutcome>> {
        match self.0.get().and_then(std::sync::Weak::upgrade) {
            Some(runner) => {
                let session = session.clone();
                Box::pin(async move { runner.run(&session, request).await })
            }
            None => Box::pin(async {
                Ok(SkillRunOutcome::Refused {
                    reason: "Skills cannot run here: no engine runs workers.".into(),
                })
            }),
        }
    }
}

/// Gives each session its own workspace under its Chum and its own gateway endpoint (§7.1, D-13).
struct GatewaySessionHost {
    home: HomeLayout,
    gateway: Arc<Gateway>,
}

impl SessionHost for GatewaySessionHost {
    fn open(&self, session: &Session) -> PortResult<SessionEnvironment> {
        let dir = chum_layout(&self.home, &session.chum_id)
            .workspace
            .join(session.id.as_str());
        std::fs::create_dir_all(&dir).map_err(|_| {
            ErrorEnvelope::new(
                ErrorCode::Unavailable,
                "A session workspace could not be created.",
            )
            .expect("non-empty message")
        })?;
        let opened = self.gateway.open_session(GatewaySession {
            session_id: session.id.clone(),
            chum_id: session.chum_id.clone(),
            kind: session.kind,
            task_id: session.task_id.clone(),
        })?;
        let invalid = |_| {
            ErrorEnvelope::new(ErrorCode::Internal, "The gateway returned an invalid endpoint.")
                .expect("non-empty message")
        };
        Ok(SessionEnvironment {
            gateway: serde_json::from_value(json!({"url": opened.url, "token": opened.token}))
                .map_err(invalid)?,
            workspace_dir: NonEmpty::new(dir.to_string_lossy().into_owned()).map_err(|_| {
                ErrorEnvelope::new(ErrorCode::Internal, "A session workspace path is empty.")
                    .expect("non-empty message")
            })?,
            tools: opened.surface.tools,
        })
    }
    fn close(&self, id: &SessionId) {
        self.gateway.close_session(id);
    }
}

/// The Client API's view of the runtime (ADR-0027): pause, health, Chum directories, coordinator wake-ups.
struct RuntimeHandle {
    control: Arc<DaemonControl>,
    engine: Option<Arc<dyn AgentEngine>>,
    models: crate::config::ModelsSection,
    connectors: Arc<ConnectorHost>,
    db: Database,
    home: HomeLayout,
    clock: Arc<dyn Clock>,
    audit: Arc<dyn AuditLog>,
    coordinator: std::sync::Weak<Coordinator>,
    secrets_kind: SecretsKind,
}

/// Which secret store the runtime opened, for `doctor` (ADR-0046).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SecretsKind {
    Keychain,
    File(FileKeySource),
}

fn secrets_check(kind: SecretsKind) -> HealthCheck {
    match kind {
        SecretsKind::Keychain => check("secrets", HealthStatus::Ok, "Secrets are in the OS keychain."),
        SecretsKind::File(FileKeySource::Passphrase) => check(
            "secrets",
            HealthStatus::Ok,
            "Secrets are in an encrypted file protected by your passphrase.",
        ),
        SecretsKind::File(FileKeySource::KeyFile) => check(
            "secrets",
            HealthStatus::Ok,
            if cfg!(windows) {
                "Secrets are in an encrypted file. Only your Windows account can read the generated key."
            } else {
                "Secrets are in an encrypted file whose generated key only your user can read. No working OS keychain was found; with one, set [secrets] store = \"keychain\"."
            },
        ),
    }
}

fn check(name: &str, status: HealthStatus, detail: impl Into<String>) -> HealthCheck {
    let detail: String = detail.into();
    HealthCheck {
        name: Text::new(name).expect("check name"),
        status,
        detail: Text::new(detail.chars().take(900).collect::<String>()).expect("bounded detail"),
    }
}

impl RuntimeHandle {
    async fn engine_checks(&self) -> Vec<HealthCheck> {
        let Some(engine) = &self.engine else {
            let none = "No model engine is configured, so tasks wait with model_unavailable; set [engine] bridge in config.toml.";
            return vec![
                check("engine", HealthStatus::Warn, none),
                check(
                    "auth",
                    HealthStatus::Unsupported,
                    "No engine, so no subscription sign-in to check.",
                ),
                check(
                    "models",
                    HealthStatus::Unsupported,
                    "No engine, so configured models cannot be resolved.",
                ),
                check(
                    "cache",
                    HealthStatus::Unsupported,
                    "No engine, so cache telemetry is unavailable (not a measured miss).",
                ),
            ];
        };
        let caps = match engine.capabilities().await {
            Ok(c) => c,
            Err(e) => {
                return vec![check(
                    "engine",
                    HealthStatus::Fail,
                    format!("The engine did not report its capabilities: {}", e.message()),
                )];
            }
        };
        let mut out = vec![check(
            "engine",
            HealthStatus::Ok,
            format!(
                "{} (bridge protocol {})",
                caps.engine.as_str(),
                caps.protocol_version.get()
            ),
        )];
        out.push(match caps.auth.state {
            AuthState::SignedIn => check("auth", HealthStatus::Ok, "Signed in."),
            AuthState::NotApplicable => {
                check("auth", HealthStatus::Unsupported, "This engine needs no sign-in.")
            }
            AuthState::SignedOut => check(
                "auth",
                HealthStatus::Fail,
                "Signed out: sign in to the ChatGPT account.",
            ),
            AuthState::Expired => check("auth", HealthStatus::Fail, "The sign-in expired: sign in again."),
        });
        // The router's own setup validation: each role's model listed by the account, in its family,
        // with the routine effort (ADR-0037, ADR-0043).
        let problems = validate_routing_config(&routing_for(&self.models), &caps.models);
        out.push(if problems.is_empty() {
            check("models", HealthStatus::Ok, "Every configured model is available.")
        } else {
            check(
                "models",
                HealthStatus::Fail,
                format!(
                    "{}. {}",
                    problems.join("; "),
                    discovery_detail(caps.discovery.as_ref())
                ),
            )
        });
        let telemetry = caps.usage_metrics.cached_input_tokens;
        let key = caps.cache.prompt_cache_key;
        out.push(if !telemetry {
            check(
                "cache",
                HealthStatus::Unsupported,
                "The engine reports no cached-token counts, so cache reuse is unmeasured, not a miss.",
            )
        } else if key == Support::Supported {
            check(
                "cache",
                HealthStatus::Ok,
                "Cached-token counts and cache keys are reported.",
            )
        } else {
            check(
                "cache",
                HealthStatus::Warn,
                "Cached-token counts are reported, but cache keys are not confirmed.",
            )
        });
        out
    }
}

impl RuntimeControl for RuntimeHandle {
    fn version(&self) -> String {
        RUNTIME_VERSION.into()
    }
    fn paused(&self) -> bool {
        self.control.runtime_paused()
    }
    fn set_paused(&self, paused: bool) {
        self.control.set_paused(paused);
    }
    fn engine(&self) -> bool {
        self.engine.is_some()
    }
    fn sign_in(&self) -> BoxFuture<'_, PortResult<EngineSignIn>> {
        Box::pin(async move {
            match &self.engine {
                Some(engine) => engine.sign_in().await,
                None => Err(ErrorEnvelope::new(
                    ErrorCode::FailedPrecondition,
                    "No model engine is configured.",
                )
                .expect("static error")),
            }
        })
    }
    fn sign_out(&self) -> BoxFuture<'_, PortResult<()>> {
        Box::pin(async move {
            match &self.engine {
                Some(engine) => engine.sign_out().await,
                None => Err(ErrorEnvelope::new(
                    ErrorCode::FailedPrecondition,
                    "No model engine is configured.",
                )
                .expect("static error")),
            }
        })
    }
    fn health(&self) -> BoxFuture<'_, Vec<HealthCheck>> {
        Box::pin(async move {
            let mut out = self.engine_checks().await;
            out.push(secrets_check(self.secrets_kind));
            out.push(match self.connectors.list() {
                Ok(all) => {
                    let degraded: Vec<String> = all
                        .iter()
                        .filter(|c| c.state == ConnectorState::Degraded)
                        .map(|c| c.connector.to_string())
                        .collect();
                    let enabled = all.iter().filter(|c| c.state == ConnectorState::Enabled).count();
                    if degraded.is_empty() {
                        check("connectors", HealthStatus::Ok, format!("{enabled} enabled."))
                    } else {
                        check(
                            "connectors",
                            HealthStatus::Warn,
                            format!("Degraded: {}.", degraded.join(", ")),
                        )
                    }
                }
                Err(e) => check("connectors", HealthStatus::Fail, e.message()),
            });
            let integrity: Result<String, _> = self
                .db
                .with_conn(|c| c.query_row("PRAGMA quick_check", [], |r| r.get(0)));
            out.push(match integrity {
                Ok(r) if r == "ok" => check(
                    "store",
                    HealthStatus::Ok,
                    "The database passes its integrity check.",
                ),
                _ => check(
                    "store",
                    HealthStatus::Fail,
                    "The database fails its integrity check.",
                ),
            });
            let now = self.clock.now();
            let newest = self
                .audit
                .list(None)
                .ok()
                .and_then(|a| a.iter().map(|e| e.at).max());
            out.push(match newest {
                Some(t) if t.get() > now.get() + 60_000 => check(
                    "clock",
                    HealthStatus::Warn,
                    "The clock is behind the newest record; schedules may fire late.",
                ),
                _ => check(
                    "clock",
                    HealthStatus::Ok,
                    format!("Runtime time is {} ms.", now.get()),
                ),
            });
            out
        })
    }
    fn prepare_chum(&self, id: &ChumId) -> PortResult<()> {
        init_chum_dirs(&self.home, id).map(|_| ())
    }
    fn wake(&self) {
        if let Some(c) = self.coordinator.upgrade() {
            let _ = c.tick();
        }
    }
}

/// The user's decisions on actions go to the gateway pipeline (INV-04).
struct PipelineDecisions(Arc<ActionPipeline>);
impl ActionControl for PipelineDecisions {
    fn approve<'a>(
        &'a self,
        id: &'a ActionId,
        client: &'a ClientId,
        payload_hash: &'a Sha256,
    ) -> BoxFuture<'a, PortResult<Action>> {
        Box::pin(async move {
            self.0
                .approve(
                    id,
                    ApproveInput {
                        client_id: client.clone(),
                        payload_hash: payload_hash.clone(),
                        ttl_ms: None,
                    },
                )
                .await
        })
    }
    fn deny(&self, id: &ActionId, client: &ClientId) -> PortResult<Action> {
        self.0.deny(id, client)
    }
    fn reconcile<'a>(&'a self, id: &'a ActionId) -> BoxFuture<'a, PortResult<Action>> {
        Box::pin(self.0.reconcile(id))
    }
    fn resolve(&self, id: &ActionId, happened: bool, client: &ClientId) -> PortResult<Action> {
        self.0.resolve(id, happened, client)
    }
}

fn log_coordinator(log: &Logger, e: &CoordinatorEvent) {
    match e {
        CoordinatorEvent::Recovered { task } => log.info("task.recovered", json!({ "task": task })),
        CoordinatorEvent::Started { task, session } => {
            log.info("task.started", json!({ "task": task, "session": session }))
        }
        CoordinatorEvent::Waiting { task, blocked } => log.info(
            "task.waiting",
            json!({ "task": task, "reason": blocked.reason, "message": blocked.message }),
        ),
        CoordinatorEvent::Finished { task, state } => {
            log.info("task.turn_finished", json!({ "task": task, "state": state }))
        }
        CoordinatorEvent::Error { task, error } => log.warn(
            "task.run_failed",
            json!({ "task": task, "code": error.code(), "message": error.message() }),
        ),
    }
}

fn log_tick(log: &Logger, r: &TickReport) {
    if !r.created.is_empty() {
        log.info("scheduler.tasks_created", json!({ "tasks": r.created }));
    }
    for (trigger, e) in &r.failed {
        log.warn(
            "scheduler.trigger_failed",
            json!({ "trigger": trigger, "code": e.code(), "message": e.message() }),
        );
    }
}

fn open_secrets(
    home: &HomeLayout,
    config: &Config,
    passphrase: Option<&str>,
    log: &Logger,
) -> Result<(Arc<dyn SecretStore>, SecretsKind), StartError> {
    let installation = installation_id(home)?;
    let keychain = || -> Arc<dyn SecretStore> { Arc::new(KeychainSecretStore::system(&installation)) };
    // Without a passphrase the store generates its own key (ADR-0046).
    let file = |passphrase: Option<&str>| -> Result<(Arc<dyn SecretStore>, SecretsKind), StartError> {
        if let Some(pass) = passphrase {
            openchums_util::register_secret(pass);
        }
        let (store, source) = open_file_secret_store(&home.secrets, passphrase)
            .map_err(|e| StartError::new(StartErrorKind::Secrets, e.message()))?;
        Ok((Arc::new(store), SecretsKind::File(source)))
    };
    let (store, kind) = match config.secrets.store {
        SecretStoreKind::File => file(passphrase)?,
        SecretStoreKind::Keychain if cfg!(windows) => {
            return Err(StartError::new(
                StartErrorKind::Secrets,
                "This Windows build supports the encrypted file secret store. Set [secrets] store to file or auto.",
            ));
        }
        SecretStoreKind::Keychain => (keychain(), SecretsKind::Keychain),
        SecretStoreKind::Auto if cfg!(windows) => file(passphrase)?,
        SecretStoreKind::Auto => {
            let run: CommandRunner = Arc::new(run_command);
            let platform = if cfg!(target_os = "macos") {
                "darwin"
            } else {
                "linux"
            };
            if keychain_available(&run, platform) {
                (keychain(), SecretsKind::Keychain)
            } else {
                file(passphrase)?
            }
        }
    };
    let (name, key) = match kind {
        SecretsKind::Keychain => ("keychain", None),
        SecretsKind::File(FileKeySource::Passphrase) => ("file", Some("passphrase")),
        SecretsKind::File(FileKeySource::KeyFile) => ("file", Some("key_file")),
    };
    log.info("secrets.opened", json!({"store": name, "key": key}));
    Ok((store, kind))
}

/// A stable identifier for this installation, created on first start; it names the keychain service and
/// scopes cache keys (ADR-0051). It is random, never a credential or personal data.
fn installation_id(home: &HomeLayout) -> Result<String, StartError> {
    let path = home.root.join("installation");
    if let Ok(existing) = std::fs::read_to_string(&path) {
        let id = existing.trim().to_owned();
        if !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Ok(id);
        }
    }
    let id = RandomIds::new(Arc::new(SystemClock)).next_body(IdKind::Chum);
    std::fs::write(&path, &id)
        .map_err(|_| StartError::new(StartErrorKind::Store, "The installation id cannot be written."))?;
    Ok(id)
}

/// Records left `installed` (their validation failed or was interrupted) are validated again at boot.
fn revalidate_installed(host: &ConnectorHost, log: &Logger) {
    for install in host.list().unwrap_or_default() {
        if install.state != ConnectorState::Installed {
            continue;
        }
        match host.validate(&install.id, &runtime_actor()) {
            Ok(_) => log.info(
                "connector.validated",
                json!({"connector": install.connector.as_str()}),
            ),
            Err(e) => log.warn(
                "connector.invalid",
                json!({"connector": install.connector.as_str(), "reason": e.message()}),
            ),
        }
    }
}

/// Install each shipped package that has never been installed, as `builtin` (ADR-0020). A package the
/// user removed stays removed; a newer shipped version is reported, and updating it is the user's decision.
fn install_builtins(host: &ConnectorHost, dir: &Path, log: &Logger) {
    let installed = host.list().unwrap_or_default();
    for package in builtin_packages(dir) {
        let manifest = scan_package(&package).ok().and_then(|s| {
            validate_manifest(
                &s.manifest,
                &s.index,
                &SemVer::new(RUNTIME_VERSION).expect("crate version is SemVer"),
            )
            .ok()
            .map(|m| (m, s.index.hash()))
        });
        let Some((manifest, hash)) = manifest else {
            log.warn(
                "connector.builtin_invalid",
                json!({"package": package.display().to_string()}),
            );
            continue;
        };
        match installed.iter().find(|c| c.connector == manifest.id) {
            None => match host.install(&package, TrustTier::Builtin, &runtime_actor()) {
                Ok(c) => log.info(
                    "connector.installed",
                    json!({"connector": c.connector.as_str(), "version": c.version.as_str(), "trust": "builtin"}),
                ),
                Err(e) => log.warn(
                    "connector.install_failed",
                    json!({"connector": manifest.id.as_str(), "reason": e.message()}),
                ),
            },
            Some(c) if c.state == ConnectorState::Removed => {}
            Some(c) if c.package_hash != hash => log.info(
                "connector.update_available",
                json!({"connector": c.connector.as_str(), "installed": c.version.as_str(),
                    "available": manifest.version.as_str()}),
            ),
            Some(_) => {}
        }
    }
}

/// Every Client API method the daemon serves.
fn client_methods_table(
    work: WorkDeps,
    conversations: Arc<Conversations>,
    repos: &Repositories,
    connectors: Arc<dyn ConnectorControl>,
    skills: Arc<SkillLibrary>,
) -> MethodTable {
    let library = LibraryDeps {
        tx: work.tx.clone(),
        chums: work.chums.clone(),
        skills: repos.skills.clone(),
        memories: repos.memories.clone(),
        audit: work.audit.clone(),
        ids: work.ids.clone(),
        clock: work.clock.clone(),
        evidence: skills.clone(),
        lifecycle: Some(skills),
        corrections: Arc::new(ConversationHandle(conversations.clone())),
    };
    let grants = repos.grants.clone();
    let artifacts = repos.artifacts.clone();
    let control = ControlDeps {
        tx: work.tx.clone(),
        chums: work.chums.clone(),
        tasks: work.tasks.clone(),
        actions: work.actions.clone(),
        grants,
        alerts: work.alerts.clone(),
        artifacts,
        audit: work.audit.clone(),
        ids: work.ids.clone(),
        clock: work.clock.clone(),
        control: work.control.clone(),
        action_control: work.action_control.clone(),
    };
    let mut t = work_methods(work);
    t.merge(conversation_methods(Arc::new(ConversationHandle(conversations))));
    t.merge(control_methods(control));
    t.merge(library_methods(library));
    t.merge(connector_methods(connectors));
    t
}

impl MemoryCorrection for ConversationHandle {
    fn correct(&self, client: &ClientId, p: &MemoryCorrectParams) -> PortResult<MemoryRecord> {
        self.0.correct_memory(client, p)
    }
}

/// The connector runtime behind the Client API's port (§11.5, §11.6, ADR-0020). Enabling, disabling,
/// removing and updating go through `ConnectorRuntime`, so connections start and stop with the records.
struct DaemonConnectors {
    host: Arc<ConnectorHost>,
    runtime: Arc<ConnectorRuntime>,
}

impl DaemonConnectors {
    async fn blocking<T: Send + 'static>(
        &self,
        f: impl FnOnce(&ConnectorHost) -> PortResult<T> + Send + 'static,
    ) -> PortResult<T> {
        let host = self.host.clone();
        tokio::task::spawn_blocking(move || f(&host)).await.map_err(|_| {
            ErrorEnvelope::new(ErrorCode::Internal, "A connector operation was interrupted.")
                .expect("non-empty message")
        })?
    }
}

fn configuration(values: JsonObject, enabled_tools: Option<Vec<ToolName>>) -> ConnectorConfiguration {
    ConnectorConfiguration {
        values,
        enabled_tools,
    }
}

impl ConnectorControl for DaemonConnectors {
    fn list(&self) -> BoxFuture<'_, PortResult<Vec<ConnectorView>>> {
        Box::pin(async move {
            let installs = self.blocking(|h| h.list()).await?;
            let tools = self.runtime.tools();
            Ok(installs
                .into_iter()
                .map(|install| {
                    let status = self.runtime.status(install.connector.as_str());
                    let prefix = format!("{}.", install.connector);
                    ConnectorView {
                        connected: status.as_ref().is_some_and(|s| s.connected),
                        tools: tools
                            .iter()
                            .filter(|t| t.name.as_str().starts_with(&prefix))
                            .map(|t| t.name.clone())
                            .collect(),
                        last_error: status.and_then(|s| s.last_error).map(|e| {
                            let mut n = 0;
                            let e: String = openchums_util::redact(&e)
                                .chars()
                                .take_while(|c| {
                                    n += c.len_utf16();
                                    n <= 2000
                                })
                                .collect();
                            Text::new(e).expect("bounded error")
                        }),
                        install,
                    }
                })
                .collect())
        })
    }
    fn install(
        &self,
        p: ConnectorInstallParams,
        actor: AuditActor,
    ) -> BoxFuture<'_, PortResult<ConnectorInstall>> {
        Box::pin(async move {
            let source = PathBuf::from(p.source.as_str());
            // A client chooses `pinned` or `untrusted`; `builtin` is not expressible (ADR-0030).
            let tier: TrustTier = p.trust.into();
            self.blocking(move |h| h.install(&source, tier, &actor)).await
        })
    }
    fn configure(
        &self,
        p: ConnectorConfigureParams,
        actor: AuditActor,
    ) -> BoxFuture<'_, PortResult<ConnectorInstall>> {
        Box::pin(async move {
            let change = configuration(p.values, p.enabled_tools);
            let id = p.connector_id;
            self.blocking(move |h| h.configure(&id, &change, &actor)).await
        })
    }
    fn enable(
        &self,
        p: ConnectorEnableParams,
        actor: AuditActor,
    ) -> BoxFuture<'_, PortResult<ConnectorInstall>> {
        Box::pin(async move {
            let options = EnableOptions {
                allow_untrusted: p.allow_untrusted.unwrap_or(false),
            };
            self.runtime.enable_with(&p.connector_id, options, &actor).await
        })
    }
    fn disable(
        &self,
        id: ConnectorInstallId,
        actor: AuditActor,
    ) -> BoxFuture<'_, PortResult<ConnectorInstall>> {
        Box::pin(async move { self.runtime.disable(&id, &actor).await })
    }
    fn remove(
        &self,
        id: ConnectorInstallId,
        actor: AuditActor,
    ) -> BoxFuture<'_, PortResult<ConnectorInstall>> {
        Box::pin(async move { self.runtime.remove(&id, &actor).await })
    }
    fn update(
        &self,
        p: ConnectorUpdateParams,
        actor: AuditActor,
    ) -> BoxFuture<'_, PortResult<ConnectorInstall>> {
        Box::pin(async move {
            let decision = p.package_hash.map(|package_hash| UpdateDecision { package_hash });
            let change = configuration(p.values.unwrap_or_default(), p.enabled_tools);
            self.runtime
                .update(
                    &p.connector_id,
                    PathBuf::from(p.source.as_str()),
                    decision,
                    change,
                    &actor,
                )
                .await
        })
    }
    fn classify(
        &self,
        p: ConnectorClassifyParams,
        actor: AuditActor,
    ) -> BoxFuture<'_, PortResult<ConnectorInstall>> {
        Box::pin(async move {
            self.runtime
                .classify_tool(&p.connector_id, &p.tool, p.effect, &actor)
                .await
        })
    }
}

/// The conversation service behind the Client API's port.
struct ConversationHandle(Arc<Conversations>);
impl ConversationControl for ConversationHandle {
    fn send(
        &self,
        client: &ClientId,
        p: ConversationSendParams,
    ) -> BoxFuture<'_, PortResult<ConversationSent>> {
        let client = client.clone();
        Box::pin(async move { self.0.send(&client, &p).await })
    }
    fn correct(
        &self,
        client: &ClientId,
        p: ConversationCorrectParams,
    ) -> BoxFuture<'_, PortResult<ConversationSent>> {
        let client = client.clone();
        Box::pin(async move { self.0.correct(&client, &p).await })
    }

    fn resume(
        &self,
        client: &ClientId,
        p: ConversationResumeParams,
    ) -> BoxFuture<'_, PortResult<ConversationResumed>> {
        let client = client.clone();
        Box::pin(async move { self.0.resume(&client, &p).await })
    }
    fn history(&self, p: &ConversationHistoryParams) -> PortResult<ConversationHistory> {
        self.0.history(p)
    }
}

/// Why the configured models were not found, from the engine's catalog read (ADR-0044).
fn discovery_detail(d: Option<&ModelDiscovery>) -> String {
    let Some(d) = d else {
        return "The engine reported no catalog read.".into();
    };
    let status = d
        .http_status
        .map(|s| format!(" (HTTP {})", s.get()))
        .unwrap_or_default();
    match d.outcome {
        DiscoveryOutcome::Listed if d.catalog.is_empty() => "The account's catalog lists no models.".into(),
        DiscoveryOutcome::Listed => format!(
            "The account's catalog lists {}.",
            d.catalog
                .iter()
                .map(NonEmpty::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        DiscoveryOutcome::NotAttempted => "The catalog was not read because no one is signed in.".into(),
        DiscoveryOutcome::AuthRequired => format!("The catalog refused the sign-in{status}."),
        DiscoveryOutcome::AccessDenied => format!("The catalog denied this account access{status}."),
        DiscoveryOutcome::SubscriptionLimited => {
            format!("The catalog is limited for this subscription right now{status}.")
        }
        DiscoveryOutcome::Rejected => format!("The catalog rejected the request{status}."),
        DiscoveryOutcome::Unavailable => "The catalog could not be reached.".into(),
        DiscoveryOutcome::InvalidCatalog => "The catalog's answer could not be read.".into(),
    }
}
