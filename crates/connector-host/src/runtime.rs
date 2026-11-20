//! Connector supervision and the gateway-facing view of live connectors (SPEC §11.4, §11.6, ADR-0018).
//!
//! Enabling starts a connection; a failed start or an unexpected exit marks the connector `degraded`
//! and retries with backoff; a successful start recovers it. Only connected connectors have a client,
//! so calls to any other connector are reported as `connector_unavailable` by the gateway.
use crate::config::ConnectorConfiguration;
use crate::errors::envelope;
use crate::events::EventIntake;
use crate::host::{ConnectorHost, EnableOptions, UpdateDecision};
use crate::launch::{EmitCredential, LaunchInputs, LaunchPlan, launch_plan};
use crate::mcp::{CallFailure, Connection, connect};
use ConnectorState::*;
use openchums_core::*;
use openchums_protocol::*;
use openchums_util::{TimerHandle, Timers};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

const NOTIFICATION_TOOL: &str = "notify.send";
const RECONCILE_PREFIX: &str = "reconcile.";
const OUTCOME_UNKNOWN: &str = "openchums/outcomeUnknown";

#[derive(Clone)]
pub struct ConnectorRuntimeDeps {
    pub host: Arc<ConnectorHost>,
    pub clock: Arc<dyn Clock>,
    pub timers: Arc<dyn Timers>,
    /// `PATH` for stdio connectors, normally the daemon's own.
    pub path: Option<OsString>,
    pub connect_timeout: Duration,
    pub call_timeout: Duration,
    /// Restart backoff: the first delay, doubled after each failure up to the maximum (milliseconds).
    pub backoff_initial_ms: i64,
    pub backoff_max_ms: i64,
    /// The event endpoint. Without it, connectors neither emit nor are polled.
    pub events: Option<Arc<EventIntake>>,
    /// How often a connected event source's poll tool is called; at least [`MIN_POLL_INTERVAL_MS`].
    pub poll_interval_ms: i64,
}

/// The shortest poll interval (ADR-0019, §15.2).
pub const MIN_POLL_INTERVAL_MS: i64 = 60_000;
/// The default poll interval (ADR-0019).
pub const DEFAULT_POLL_INTERVAL_MS: i64 = 300_000;

impl ConnectorRuntimeDeps {
    /// ADR-0018 defaults: 30 s to connect, 60 s per call, backoff from 1 s to 5 min.
    pub fn new(host: Arc<ConnectorHost>, clock: Arc<dyn Clock>, timers: Arc<dyn Timers>) -> Self {
        Self {
            host,
            clock,
            timers,
            path: None,
            connect_timeout: Duration::from_secs(30),
            call_timeout: Duration::from_secs(60),
            backoff_initial_ms: 1_000,
            backoff_max_ms: 300_000,
            events: None,
            poll_interval_ms: DEFAULT_POLL_INTERVAL_MS,
        }
    }
}

/// What the runtime knows about one connector's connection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConnectorStatus {
    pub connected: bool,
    pub transport: Option<McpTransport>,
    /// The negotiated MCP revision of the current connection.
    pub protocol_version: Option<String>,
    /// Failures since the last successful start.
    pub failures: u32,
    pub last_error: Option<String>,
    /// MCP tool names that are not valid tool names, so they are not exposed.
    pub unsupported_tools: Vec<String>,
    /// The last lines a stdio server wrote to standard error, redacted.
    pub stderr: Vec<String>,
    /// Successful polls of the current connection.
    pub polls: u64,
    /// Why the last poll failed, redacted; cleared by a successful poll.
    pub last_poll_error: Option<String>,
}

struct Live {
    conn: Arc<Connection>,
    install: ConnectorInstall,
    manifest: Arc<ConnectorManifest>,
    /// The emit credential of this connection, revoked when it stops.
    emit: Option<EmitCredential>,
}

#[derive(Default)]
struct Slot {
    generation: u64,
    live: Option<Live>,
    retry: Option<TimerHandle>,
    poll: Option<TimerHandle>,
    /// The cursor the last poll returned, passed to the next one (in memory only, ADR-0019).
    cursor: Option<String>,
    status: ConnectorStatus,
}

impl Slot {
    /// Stop the current connection: cancel timers, close it and revoke its emit credential.
    fn retire(&mut self, events: Option<&Arc<EventIntake>>) -> Option<Live> {
        if let Some(r) = self.retry.take() {
            r.cancel();
        }
        if let Some(p) = self.poll.take() {
            p.cancel();
        }
        self.cursor = None;
        let live = self.live.take()?;
        live.conn.shutdown();
        if let (Some(events), Some(emit)) = (events, &live.emit) {
            events.revoke(emit);
        }
        Some(live)
    }
}

pub struct ConnectorRuntime {
    d: ConnectorRuntimeDeps,
    slots: Mutex<BTreeMap<String, Slot>>,
    handle: tokio::runtime::Handle,
    me: Weak<ConnectorRuntime>,
}

fn internal(message: &str) -> ErrorEnvelope {
    envelope(ErrorCode::Internal, message)
}

impl ConnectorRuntime {
    /// Must be called inside a Tokio runtime, which runs connections and retries.
    pub fn new(d: ConnectorRuntimeDeps) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            d,
            slots: Mutex::new(BTreeMap::new()),
            handle: tokio::runtime::Handle::current(),
            me: me.clone(),
        })
    }

    fn slots(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Slot>> {
        self.slots.lock().unwrap_or_else(|p| p.into_inner())
    }

    async fn blocking<T: Send + 'static>(
        &self,
        f: impl FnOnce(&ConnectorHost) -> PortResult<T> + Send + 'static,
    ) -> PortResult<T> {
        let host = self.d.host.clone();
        tokio::task::spawn_blocking(move || f(&host))
            .await
            .map_err(|_| internal("A connector operation was interrupted."))?
    }

    /// Start every connector that should be running (`enabled` or `degraded`), at boot.
    pub async fn boot(&self) -> PortResult<()> {
        let installs = self.blocking(|h| h.list()).await?;
        for i in installs {
            if matches!(i.state, Enabled | Degraded) {
                self.start(&i.id).await?;
            }
        }
        Ok(())
    }

    /// Record `enabled` and start the connection. A failed start leaves the connector `degraded`,
    /// retrying; the returned record says which.
    pub async fn enable(&self, id: &ConnectorInstallId, actor: &AuditActor) -> PortResult<ConnectorInstall> {
        self.enable_with(id, EnableOptions::default(), actor).await
    }

    /// `enable` with the user's options, such as the explicit decision to run an untrusted connector.
    pub async fn enable_with(
        &self,
        id: &ConnectorInstallId,
        options: EnableOptions,
        actor: &AuditActor,
    ) -> PortResult<ConnectorInstall> {
        let (id, actor) = (id.clone(), actor.clone());
        let install = self
            .blocking(move |h| h.enable_with(&id, options, &actor))
            .await?;
        self.start(&install.id).await
    }

    /// Update a connector to the package at `source` (ADR-0020). The decision is checked first, so a
    /// refused update leaves a running connector running. A running connector is stopped, updated and
    /// started again; if the update fails, the previous version is started again.
    pub async fn update(
        &self,
        id: &ConnectorInstallId,
        source: std::path::PathBuf,
        decision: Option<UpdateDecision>,
        change: ConnectorConfiguration,
        actor: &AuditActor,
    ) -> PortResult<ConnectorInstall> {
        let install = self.d.host.get(id)?;
        let running = matches!(install.state, Enabled | Degraded);
        if running {
            let (id, source) = (id.clone(), source.clone());
            let plan = self.blocking(move |h| h.plan_update(&id, &source)).await?;
            if !plan.decided_by(decision.as_ref(), actor) {
                return Err(plan.decision_needed());
            }
            self.disable(&install.id, actor).await?;
        }
        let (uid, uactor) = (id.clone(), actor.clone());
        let updated = self
            .blocking(move |h| h.update(&uid, &source, decision.as_ref(), &change, &uactor))
            .await;
        if running {
            let options = EnableOptions {
                allow_untrusted: install.trust_tier == TrustTier::Untrusted,
            };
            let restarted = self.enable_with(id, options, actor).await;
            if updated.is_ok() {
                return restarted;
            }
        }
        updated
    }

    /// Stop the connection, then record `disabled`.
    pub async fn disable(&self, id: &ConnectorInstallId, actor: &AuditActor) -> PortResult<ConnectorInstall> {
        let install = self.d.host.get(id)?;
        self.stop(install.connector.as_str());
        let (id, actor) = (id.clone(), actor.clone());
        self.blocking(move |h| h.disable(&id, &actor)).await
    }

    /// Stop the connection, then remove the connector (§11.6).
    pub async fn remove(&self, id: &ConnectorInstallId, actor: &AuditActor) -> PortResult<ConnectorInstall> {
        let install = self.d.host.get(id)?;
        self.stop(install.connector.as_str());
        self.slots().remove(install.connector.as_str());
        let (id, actor) = (id.clone(), actor.clone());
        self.blocking(move |h| h.remove(&id, &actor)).await
    }

    /// Classify a tool its manifest does not declare; a live connection sees the change at once.
    pub async fn classify_tool(
        &self,
        id: &ConnectorInstallId,
        tool: &ToolName,
        effect: Option<EffectClass>,
        actor: &AuditActor,
    ) -> PortResult<ConnectorInstall> {
        let (id, tool, actor) = (id.clone(), tool.clone(), actor.clone());
        let install = self
            .blocking(move |h| h.classify_tool(&id, &tool, effect, &actor))
            .await?;
        if let Some(live) = self
            .slots()
            .get_mut(install.connector.as_str())
            .and_then(|s| s.live.as_mut())
        {
            live.install = install.clone();
        }
        Ok(install)
    }

    /// Stop every connection, cancel retries and polls and revoke emit tokens, without changing any install
    /// record: the next `boot` starts enabled and degraded connectors again (daemon shutdown).
    pub fn shutdown(&self) {
        let mut slots = self.slots();
        for slot in slots.values_mut() {
            slot.generation += 1;
            slot.retire(self.d.events.as_ref());
            slot.status.connected = false;
        }
    }

    fn stop(&self, connector: &str) {
        let mut slots = self.slots();
        let slot = slots.entry(connector.to_owned()).or_default();
        slot.generation += 1;
        slot.retire(self.d.events.as_ref());
        slot.status = ConnectorStatus::default();
    }

    /// Connect a connector that should be running, replacing any current connection.
    pub async fn start(&self, id: &ConnectorInstallId) -> PortResult<ConnectorInstall> {
        let install = self.d.host.get(id)?;
        let name = install.connector.as_str().to_owned();
        let generation = {
            let mut slots = self.slots();
            let slot = slots.entry(name.clone()).or_default();
            slot.generation += 1;
            slot.retire(self.d.events.as_ref());
            slot.generation
        };
        if !matches!(install.state, Enabled | Degraded) {
            return Ok(install);
        }
        match self.connect(id).await {
            Ok((conn, source_install, manifest, emit)) => {
                let conn = Arc::new(conn);
                let polled = manifest.poll_tool.is_some() && self.d.events.is_some();
                {
                    let mut slots = self.slots();
                    let slot = slots.entry(name.clone()).or_default();
                    if slot.generation != generation {
                        conn.shutdown();
                        if let (Some(events), Some(emit)) = (&self.d.events, &emit) {
                            events.revoke(emit);
                        }
                        return self.d.host.get(id);
                    }
                    slot.status = ConnectorStatus {
                        connected: true,
                        transport: manifest.launch.as_ref().map(|l| l.transport),
                        protocol_version: Some(conn.protocol_version.clone()),
                        failures: 0,
                        last_error: None,
                        unsupported_tools: conn
                            .tools
                            .iter()
                            .filter(|t| ConnectorToolName::new(t.name.as_ref()).is_err())
                            .map(|t| t.name.to_string())
                            .collect(),
                        stderr: vec![],
                        polls: 0,
                        last_poll_error: None,
                    };
                    slot.live = Some(Live {
                        conn: conn.clone(),
                        install: source_install,
                        manifest: Arc::new(manifest),
                        emit,
                    });
                }
                if polled {
                    let me = self.me.clone();
                    let name = name.clone();
                    self.handle.spawn(async move {
                        if let Some(rt) = me.upgrade() {
                            rt.poll(&name, generation).await;
                        }
                    });
                }
                if let Some(exited) = conn.exited() {
                    let me = self.me.clone();
                    let name = name.clone();
                    self.handle.spawn(async move {
                        if exited.await.is_ok()
                            && let Some(rt) = me.upgrade()
                        {
                            rt.failed(&name, generation, "The connector process exited.")
                                .await;
                        }
                    });
                }
                let current = self.d.host.get(id)?;
                if current.state == Degraded {
                    let id = id.clone();
                    return self.blocking(move |h| h.recover(&id)).await;
                }
                Ok(current)
            }
            Err(e) => {
                // A package that no longer matches its pinned hash, or a launch that cannot be built,
                // is not repaired by retrying (ADR-0020).
                let retry = e.code() != ErrorCode::FailedPrecondition;
                self.failed_with(&name, generation, e.message(), retry).await;
                self.d.host.get(id)
            }
        }
    }

    async fn connect(
        &self,
        id: &ConnectorInstallId,
    ) -> PortResult<(
        Connection,
        ConnectorInstall,
        ConnectorManifest,
        Option<EmitCredential>,
    )> {
        let id = id.clone();
        let source = self.blocking(move |h| h.launch_inputs(&id)).await?;
        for dir in [source.state_dir.clone(), source.state_dir.join("tmp")] {
            openchums_util::private_fs::create_private_dir(&dir)
                .map_err(|_| internal("The connector's state directory could not be prepared."))?;
        }
        // A stdio event source posts events with a credential that lives as long as this connection.
        let emits = source.manifest.has_role(ConnectorRole::EventSource)
            && !source.manifest.events.is_empty()
            && source
                .manifest
                .launch
                .as_ref()
                .is_some_and(|l| l.transport == McpTransport::Stdio);
        let emit = match &self.d.events {
            Some(events) if emits => Some(events.register(Arc::new(source.manifest.clone()))),
            _ => None,
        };
        let revoke = |emit: &Option<EmitCredential>| {
            if let (Some(events), Some(emit)) = (&self.d.events, emit) {
                events.revoke(emit);
            }
        };
        let plan = launch_plan(LaunchInputs {
            manifest: &source.manifest,
            config: &source.install.config,
            secrets: &source.secrets,
            auth: source.auth.clone(),
            package_dir: &source.package_dir,
            state_dir: &source.state_dir,
            path: self.d.path.clone(),
            emit: emit.as_ref(),
        });
        let plan: LaunchPlan = match plan {
            Ok(p) => p,
            Err(e) => {
                revoke(&emit);
                return Err(e);
            }
        };
        match connect(&plan, self.d.connect_timeout, self.d.call_timeout).await {
            Ok(conn) => Ok((conn, source.install, source.manifest, emit)),
            Err(e) => {
                revoke(&emit);
                Err(e)
            }
        }
    }

    /// Boxed: a poll schedules the next poll.
    fn poll<'a>(&'a self, name: &'a str, generation: u64) -> BoxFuture<'a, ()> {
        Box::pin(self.poll_inner(name, generation))
    }

    /// Call the connection's poll tool once, ingest what it returns, and schedule the next poll. Polls of
    /// one connector never overlap: the next is scheduled only when this one ends (ADR-0019).
    async fn poll_inner(&self, name: &str, generation: u64) {
        let Some(events) = self.d.events.clone() else {
            return;
        };
        let (conn, manifest, cursor) = {
            let slots = self.slots();
            let Some(slot) = slots.get(name).filter(|s| s.generation == generation) else {
                return;
            };
            let Some(live) = &slot.live else {
                return;
            };
            (live.conn.clone(), live.manifest.clone(), slot.cursor.clone())
        };
        let Some(tool) = manifest.poll_tool.clone() else {
            return;
        };
        let mut arguments = JsonObject::new();
        if let Some(c) = cursor {
            arguments.insert("cursor".into(), Value::String(c));
        }
        let outcome = match conn.call(tool.as_str(), arguments, None).await {
            Ok(result) => match poll_result(&result) {
                Ok(r) => match events.ingest(&manifest, &r.events).await {
                    Ok(_) => Ok(r.cursor.map(|c| c.as_str().to_owned())),
                    Err(e) => Err(e.message().to_owned()),
                },
                Err(message) => Err(message.to_owned()),
            },
            Err(CallFailure::Rejected(message)) => Err(format!("The poll tool rejected the call: {message}")),
            Err(CallFailure::Unavailable) => {
                if conn.is_closed() {
                    self.failed(name, generation, "The connection to the connector closed.")
                        .await;
                    return;
                }
                Err("The poll call did not complete.".to_owned())
            }
        };
        let mut slots = self.slots();
        let Some(slot) = slots.get_mut(name).filter(|s| s.generation == generation) else {
            return;
        };
        match outcome {
            Ok(cursor) => {
                slot.status.polls += 1;
                slot.status.last_poll_error = None;
                slot.cursor = cursor;
            }
            Err(message) => slot.status.last_poll_error = Some(openchums_util::redact(&message)),
        }
        let interval = self.d.poll_interval_ms.max(MIN_POLL_INTERVAL_MS);
        let at = EpochMs::new(self.d.clock.now().get().saturating_add(interval))
            .unwrap_or_else(|_| self.d.clock.now());
        let me = self.me.clone();
        let handle = self.handle.clone();
        let name = name.to_owned();
        slot.poll = Some(self.d.timers.at(
            at,
            Box::new(move || {
                handle.spawn(async move {
                    if let Some(rt) = me.upgrade() {
                        rt.poll(&name, generation).await;
                    }
                });
            }),
        ));
    }

    /// Handle a failure of the given connection generation once: drop the connection, mark the
    /// connector `degraded`, and schedule a retry with backoff.
    fn failed<'a>(&'a self, name: &'a str, generation: u64, error: &'a str) -> BoxFuture<'a, ()> {
        self.failed_with(name, generation, error, true)
    }

    fn failed_with<'a>(
        &'a self,
        name: &'a str,
        generation: u64,
        error: &'a str,
        retry: bool,
    ) -> BoxFuture<'a, ()> {
        Box::pin(self.failed_inner(name, generation, error, retry))
    }

    async fn failed_inner(&self, name: &str, generation: u64, error: &str, retry: bool) {
        let retry_generation;
        let delay;
        {
            let mut slots = self.slots();
            let Some(slot) = slots.get_mut(name) else {
                return;
            };
            if slot.generation != generation {
                return;
            }
            slot.generation += 1;
            retry_generation = slot.generation;
            if let Some(live) = slot.retire(self.d.events.as_ref()) {
                slot.status.stderr = live.conn.stderr_tail();
            }
            slot.status.connected = false;
            slot.status.failures += 1;
            slot.status.last_error = Some(openchums_util::redact(error));
            let doublings = slot.status.failures.saturating_sub(1).min(30);
            delay = self
                .d
                .backoff_initial_ms
                .saturating_mul(1i64 << doublings)
                .min(self.d.backoff_max_ms);
            let me = self.me.clone();
            let handle = self.handle.clone();
            let name = name.to_owned();
            let at = EpochMs::new(self.d.clock.now().get().saturating_add(delay))
                .unwrap_or_else(|_| self.d.clock.now());
            if retry {
                slot.retry = Some(self.d.timers.at(
                    at,
                    Box::new(move || {
                        handle.spawn(async move {
                            if let Some(rt) = me.upgrade() {
                                rt.retry(&name, retry_generation).await;
                            }
                        });
                    }),
                ));
            }
        }
        let _ = delay;
        let install = self
            .d
            .host
            .list()
            .ok()
            .and_then(|all| all.into_iter().find(|i| i.connector.as_str() == name));
        if let Some(i) = install
            && i.state == Enabled
        {
            let id = i.id.clone();
            let _ = self.blocking(move |h| h.degrade(&id)).await;
        }
    }

    /// Boxed: a retry starts the connector again, and a start can schedule a retry.
    fn retry<'a>(&'a self, name: &'a str, generation: u64) -> BoxFuture<'a, ()> {
        Box::pin(self.retry_inner(name, generation))
    }

    async fn retry_inner(&self, name: &str, generation: u64) {
        let current = self.slots().get(name).map(|s| s.generation);
        if current != Some(generation) {
            return;
        }
        let install = self
            .d
            .host
            .list()
            .ok()
            .and_then(|all| all.into_iter().find(|i| i.connector.as_str() == name));
        if let Some(i) = install
            && matches!(i.state, Enabled | Degraded)
        {
            let _ = self.start(&i.id).await;
        }
    }

    pub fn status(&self, connector: &str) -> Option<ConnectorStatus> {
        self.slots().get(connector).map(|s| {
            let mut status = s.status.clone();
            if let Some(live) = &s.live {
                status.stderr = live.conn.stderr_tail();
            }
            status
        })
    }

    /// The tools of connected connectors that are enabled and served, in name order. Effects, destination
    /// parameters and output trust come from the manifest; undeclared tools take the user's
    /// classification or none, which the gateway treats as `external.irreversible` (§10.1).
    pub fn tools(&self) -> Vec<ToolDescriptor> {
        let slots = self.slots();
        let mut out = vec![];
        for live in slots.values().filter_map(|s| s.live.as_ref()) {
            for tool in &live.conn.tools {
                let Ok(local) = ConnectorToolName::new(tool.name.as_ref()) else {
                    continue;
                };
                let name = local.qualified(&live.manifest.id);
                if !live.install.enabled_tools.contains(&name)
                    || is_reconciliation_tool(&live.manifest, local.as_str())
                    || (local.as_str() == NOTIFICATION_TOOL
                        && live.manifest.has_role(ConnectorRole::Notification))
                {
                    continue;
                }
                let declared = live.manifest.tools.iter().find(|t| t.name == local);
                out.push(ToolDescriptor {
                    description: tool.description.as_deref().unwrap_or_default().to_owned(),
                    input_schema: Value::Object((*tool.input_schema).clone()),
                    effect: declared
                        .map(|d| d.effect)
                        .or_else(|| live.install.tool_effects.get(&name).copied()),
                    destination_params: declared.filter(|d| !d.destination_params.is_empty()).map(|d| {
                        d.destination_params
                            .iter()
                            .map(|p| p.as_str().to_owned())
                            .collect()
                    }),
                    account: None,
                    output_trust: declared.and_then(|d| d.output_trust),
                    name,
                });
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// Send alert references using an owner-selected notification-role connector.
    pub fn notifier(self: &Arc<Self>, connector: ConnectorName) -> Arc<dyn Notifier> {
        Arc::new(ConnectorNotifier {
            runtime: self.clone(),
            connector,
        })
    }

    /// The client for a connected connector, by namespace; `None` when it is not connected.
    pub fn client(&self, namespace: &str) -> Option<Arc<dyn ConnectorClient>> {
        let slots = self.slots();
        let slot = slots.get(namespace)?;
        let live = slot.live.as_ref()?;
        Some(Arc::new(LiveClient {
            conn: live.conn.clone(),
            manifest: live.manifest.clone(),
            name: namespace.to_owned(),
            generation: slot.generation,
            runtime: self.me.clone(),
        }))
    }
}

struct ConnectorNotifier {
    runtime: Arc<ConnectorRuntime>,
    connector: ConnectorName,
}

impl Notifier for ConnectorNotifier {
    fn notify(&self, alert: Alert) -> BoxFuture<'_, PortResult<()>> {
        Box::pin(async move {
            let unavailable = || envelope(ErrorCode::Unavailable, "Notification delivery is unavailable.");
            let tool = ConnectorToolName::new(NOTIFICATION_TOOL).expect("static tool name");
            let qualified = tool.qualified(&self.connector);
            let conn = self
                .runtime
                .slots()
                .get(self.connector.as_str())
                .and_then(|slot| slot.live.as_ref())
                .filter(|live| {
                    live.manifest.has_role(ConnectorRole::Notification)
                        && live.install.enabled_tools.contains(&qualified)
                        && live.conn.tools.iter().any(|tool| tool.name == NOTIFICATION_TOOL)
                })
                .map(|live| live.conn.clone())
                .ok_or_else(unavailable)?;
            let arguments = JsonObject::from_iter([
                ("alertId".into(), json!(alert.id)),
                ("kind".into(), json!(alert.kind)),
            ]);
            let outcome = conn
                .call(NOTIFICATION_TOOL, arguments, None)
                .await
                .map_err(|_| unavailable())?;
            if outcome.is_error == Some(true) {
                return Err(unavailable());
            }
            Ok(())
        })
    }
}

struct LiveClient {
    conn: Arc<Connection>,
    manifest: Arc<ConnectorManifest>,
    name: String,
    generation: u64,
    runtime: Weak<ConnectorRuntime>,
}

fn is_reconciliation_tool(manifest: &ConnectorManifest, name: &str) -> bool {
    name.strip_prefix(RECONCILE_PREFIX).is_some_and(|target| {
        manifest
            .tools
            .iter()
            .any(|tool| tool.name.as_str() == target && tool.reconcile)
    })
}

fn text_result(text: String) -> ToolCallResult {
    ToolCallResult {
        content: vec![json!({"type": "text", "text": text})],
        is_error: true,
        structured_content: None,
    }
}

impl ConnectorClient for LiveClient {
    fn call_tool(&self, call: ConnectorToolCall) -> BoxFuture<'_, PortResult<ToolCallResult>> {
        Box::pin(async move {
            if !self.conn.tools.iter().any(|t| t.name == call.tool) {
                return Ok(text_result(format!(
                    "{}.{} is not served by this connector; nothing was done.",
                    self.name, call.tool
                )));
            }
            let declared = self
                .manifest
                .tools
                .iter()
                .find(|tool| tool.name.as_str() == call.tool);
            let meta = declared.is_some_and(|tool| tool.idempotency_key).then(|| {
                let mut m = JsonObject::new();
                m.insert("openchums/idempotencyKey".into(), json!(call.idempotency_key));
                m
            });
            match self.conn.call(&call.tool, call.arguments, meta).await {
                Ok(result) => {
                    if declared.is_some_and(|tool| is_external_effect(tool.effect))
                        && result.is_error == Some(true)
                        && result.meta.as_ref().and_then(|meta| meta.0.get(OUTCOME_UNKNOWN))
                            == Some(&Value::Bool(true))
                    {
                        return Err(envelope(
                            ErrorCode::Unavailable,
                            "The connector could not confirm the outcome of the write.",
                        ));
                    }
                    let v = serde_json::to_value(&result)
                        .map_err(|_| internal("A connector result could not be read."))?;
                    Ok(ToolCallResult {
                        content: v["content"].as_array().cloned().unwrap_or_default(),
                        is_error: v["isError"].as_bool().unwrap_or(false),
                        structured_content: v.get("structuredContent").filter(|x| !x.is_null()).cloned(),
                    })
                }
                Err(CallFailure::Rejected(message)) => Ok(text_result(format!(
                    "The connector rejected the call: {}",
                    openchums_util::redact(&message)
                ))),
                Err(CallFailure::Unavailable) => {
                    if self.conn.is_closed()
                        && let Some(rt) = self.runtime.upgrade()
                    {
                        rt.failed(
                            &self.name,
                            self.generation,
                            "The connection to the connector closed.",
                        )
                        .await;
                    }
                    Err(envelope(
                        ErrorCode::Unavailable,
                        format!(
                            "Connector {} is unavailable; the outcome of this call is unknown.",
                            self.name
                        ),
                    ))
                }
            }
        })
    }

    /// Run a manifest-declared check using ordinary MCP tools/call (ADR-0068, INV-08).
    fn reconcile(&self, call: ConnectorToolCall) -> BoxFuture<'_, PortResult<ReconcileOutcome>> {
        Box::pin(async move {
            let name = format!("{RECONCILE_PREFIX}{}", call.tool);
            if !is_reconciliation_tool(&self.manifest, &name)
                || !self.conn.tools.iter().any(|tool| tool.name == name)
            {
                return Ok(ReconcileOutcome::Unknown);
            }
            let arguments = JsonObject::from_iter([("idempotencyKey".into(), json!(call.idempotency_key))]);
            let Ok(result) = self.conn.call(&name, arguments, None).await else {
                return Ok(ReconcileOutcome::Unknown);
            };
            if result.is_error == Some(true) {
                return Ok(ReconcileOutcome::Unknown);
            }
            Ok(
                match result
                    .structured_content
                    .as_ref()
                    .and_then(|data| data["outcome"].as_str())
                {
                    Some("succeeded") => ReconcileOutcome::Succeeded,
                    Some("not_found") => ReconcileOutcome::NotFound,
                    _ => ReconcileOutcome::Unknown,
                },
            )
        })
    }
}

/// A poll tool's result: `structuredContent`, or else the first text content as JSON (ADR-0019).
fn poll_result(result: &rmcp::model::CallToolResult) -> Result<PollResult, &'static str> {
    let v = serde_json::to_value(result).map_err(|_| "The poll result could not be read.")?;
    if v["isError"].as_bool() == Some(true) {
        return Err("The poll tool reported an error.");
    }
    let invalid = "The poll tool returned no valid poll result.";
    match v.get("structuredContent").filter(|s| !s.is_null()) {
        Some(structured) => serde_json::from_value(structured.clone()).map_err(|_| invalid),
        None => {
            let text = v["content"]
                .as_array()
                .and_then(|c| c.iter().find(|b| b["type"] == "text"))
                .and_then(|b| b["text"].as_str())
                .ok_or(invalid)?;
            serde_json::from_str(text).map_err(|_| invalid)
        }
    }
}
