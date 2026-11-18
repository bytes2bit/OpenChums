//! Each `openchums` command against an in-process runtime (PLAN S-076): the daemon library on a temporary
//! home with the fake engine, and the CLI's `run` with captured output.
use openchums_cli::*;
use openchums_core::*;
use openchums_daemon::*;
use openchums_engine::*;
use openchums_protocol::*;
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const PASSPHRASE: &str = "cli-test-passphrase-not-real";

fn temp_home() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(
        home.join("config.toml"),
        "[runtime]\nlisten = \"127.0.0.1:0\"\n\n[secrets]\nstore = \"file\"\n",
    )
    .unwrap();
    (temp, home)
}

fn env(input: &str) -> Env {
    Env {
        openchums_home: None,
        user_home: None,
        configure: None,
        stop: None,
        input: Box::new(std::io::Cursor::new(input.as_bytes().to_vec())),
        reply_wait: Duration::from_secs(10),
    }
}

/// Run one command line against `home` and return its result and output.
async fn cli(home: &Path, args: &[&str], input: &str) -> (Result<(), CliError>, String) {
    let mut all = vec!["--home".to_owned(), home.display().to_string()];
    all.extend(args.iter().map(|s| s.to_string()));
    let mut out = Vec::new();
    let r = run(&all, env(input), &mut out).await;
    (r, String::from_utf8(out).unwrap())
}

async fn ok(home: &Path, args: &[&str]) -> String {
    let (r, out) = cli(home, args, "").await;
    if let Err(e) = r {
        panic!("{args:?} failed: {}\n{out}", e.message);
    }
    out
}

fn options(temp: &Path, home: &Path, engine: Option<Arc<dyn AgentEngine>>) -> DaemonOptions {
    let mut o = DaemonOptions::new(home);
    o.secrets_passphrase = Some(PASSPHRASE.into());
    o.builtin_connectors = Some(temp.join("no-builtins"));
    o.log_sink = Some(Box::new(std::io::sink()));
    o.engine = engine;
    o
}

/// A paired CLI and a running in-process runtime with the fake engine.
struct Rt {
    temp: tempfile::TempDir,
    home: PathBuf,
    daemon: Daemon,
}

async fn runtime(script: FakeScript) -> Rt {
    let (temp, home) = temp_home();
    ok(&home, &["init"]).await;
    let engine = Arc::new(FakeEngine::new(FakeEngineOptions {
        script,
        ..Default::default()
    }));
    let daemon = Daemon::start(options(temp.path(), &home, Some(engine)))
        .await
        .unwrap_or_else(|e| panic!("{}", e.message));
    Rt { temp, home, daemon }
}

impl Rt {
    async fn with_chum(&self) -> ChumId {
        let out = ok(
            &self.home,
            &[
                "chums",
                "create",
                "Ledger",
                "--timezone",
                "Europe/Paris",
                "--locale",
                "fr-FR",
            ],
        )
        .await;
        let id = out.split('(').nth(1).unwrap().trim_end_matches(").\n").to_owned();
        ChumId::new(id).unwrap()
    }
    fn task(&self, chum: &ChumId, id: &str, state: TaskState) -> Task {
        let now = self.daemon.clock.now();
        let mut t: Task = serde_json::from_value(json!({"id": id, "chumId": chum, "idempotencyKey": format!("k-{id}"),
            "title": format!("Report {id}"), "state": "running", "leases": [], "budget": {}, "routePolicy": {},
            "createdAt": now, "updatedAt": now}))
        .unwrap();
        self.daemon.repos.tasks.insert_if_new(&t).unwrap();
        if state != TaskState::Running {
            t.state = state;
            self.daemon.repos.tasks.update(&t).unwrap();
        }
        t
    }
    async fn stop(self) {
        self.daemon.shutdown().await;
        drop(self.temp);
    }
}

fn say(text: &'static str) -> FakeScript {
    constant_script(vec![FakeStep::Say(text.into())])
}

#[tokio::test]
async fn init_creates_the_home_and_pairs_this_cli_once() {
    use std::os::unix::fs::PermissionsExt;
    let (_temp, home) = temp_home();
    let out = ok(&home, &["init", "--name", "Terminal"]).await;
    assert!(out.contains("Paired this CLI as client client_"), "{out}");
    assert!(out.contains("(Terminal)"), "{out}");
    let token = home.join(CLI_TOKEN_FILE);
    assert_eq!(
        std::fs::metadata(&token).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // The runtime keeps only the token's hash (INV-05).
    let secret = std::fs::read_to_string(&token).unwrap();
    let db = std::fs::read(home.join("openchums.db")).unwrap_or_default();
    assert!(!String::from_utf8_lossy(&db).contains(&secret));
    let (again, _) = cli(&home, &["init"], "").await;
    assert!(again.unwrap_err().message.contains("already initialized"));
    // Without a running runtime, client commands say how to start it.
    let (r, _) = cli(&home, &["status"], "").await;
    assert!(r.unwrap_err().message.contains("openchums start"));
}

#[tokio::test]
async fn start_runs_the_runtime_in_the_foreground_until_stopped() {
    let (temp, home) = temp_home();
    ok(&home, &["init"]).await;
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let args = vec![
        "--home".to_owned(),
        home.display().to_string(),
        "start".to_owned(),
    ];
    let t = temp.path().to_path_buf();
    let h = home.clone();
    let running = tokio::spawn(async move {
        let mut e = env("");
        e.configure = Some(Box::new(move |o: &mut DaemonOptions| {
            *o = options(&t, &h, None);
        }));
        e.stop = Some(Box::pin(async move {
            let _ = stopped.await;
        }));
        let mut out = Vec::new();
        let r = run(&args, e, &mut out).await;
        (r, String::from_utf8(out).unwrap())
    });
    for _ in 0..500 {
        if home.join(CLIENT_API_URL_FILE).exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let status = ok(&home, &["status"]).await;
    assert!(status.starts_with("OpenChums 0.1.0, no model engine"), "{status}");
    stop.send(()).unwrap();
    let (r, out) = running.await.unwrap();
    r.unwrap();
    assert!(out.contains("OpenChums is running at ws://127.0.0.1:"), "{out}");
    assert!(out.ends_with("Stopped.\n"), "{out}");
}

#[tokio::test]
async fn status_and_chums_report_runtime_state() {
    let rt = runtime(say("ok")).await;
    let none = ok(&rt.home, &["status"]).await;
    assert!(none.contains("No Chums yet."), "{none}");
    let chum = rt.with_chum().await;
    let list = ok(&rt.home, &["chums"]).await;
    assert_eq!(list, format!("{chum}  Ledger\n"));
    rt.task(&chum, "task_000001", TaskState::WaitingInput);
    let status = ok(&rt.home, &["status"]).await;
    assert!(
        status.contains("Ledger: waiting_input\n  - waiting_input: Report task_000001"),
        "{status}"
    );
    rt.stop().await;
}

#[tokio::test]
async fn chat_sends_messages_and_prints_the_replies() {
    let rt = runtime(say("Hello from Ledger.")).await;
    let chum = rt.with_chum().await;
    let out = ok(&rt.home, &["chat", "Good", "morning"]).await;
    assert_eq!(out, "Hello from Ledger.\n");
    // A status question is answered from the store; lines of stdin are messages too.
    let (r, out) = cli(&rt.home, &["chat"], "What are you working on?\n").await;
    r.unwrap();
    assert_eq!(out, "I'm not working on anything right now.\n");
    // An answer to a task's question goes to that task.
    let t = rt.task(&chum, "task_000002", TaskState::Running);
    let session: Session = serde_json::from_value(json!({"id": "ses_000002", "chumId": chum,
        "kind": "task", "taskId": t.id, "state": "active", "tainted": false, "continuations": [],
        "turns": 0, "createdAt": rt.daemon.clock.now()}))
    .unwrap();
    rt.daemon.repos.sessions.insert(&session).unwrap();
    let mut waiting = t.clone();
    waiting.state = TaskState::WaitingInput;
    waiting.owner_session_id = Some(session.id.clone());
    rt.daemon.repos.tasks.update(&waiting).unwrap();
    let out = ok(&rt.home, &["chat", "--task", "task_000002", "Sheet", "2"]).await;
    assert_eq!(out, "Hello from Ledger.\n", "the task's reply in its session");
    rt.stop().await;
}

#[tokio::test]
async fn tasks_lists_shows_and_cancels() {
    let rt = runtime(say("ok")).await;
    let chum = rt.with_chum().await;
    rt.task(&chum, "task_000003", TaskState::WaitingInput);
    let list = ok(&rt.home, &["tasks"]).await;
    assert_eq!(list, "task_000003  waiting_input  Report task_000003\n");
    let shown = ok(&rt.home, &["tasks", "show", "task_000003"]).await;
    assert!(shown.contains("task.created  Report task_000003"), "{shown}");
    let cancelled = ok(&rt.home, &["tasks", "cancel", "task_000003"]).await;
    assert_eq!(cancelled, "Cancelled task_000003.\n");
    assert_eq!(ok(&rt.home, &["tasks"]).await, "No tasks.\n");
    let all = ok(&rt.home, &["tasks", "--all", "--chum", "Ledger"]).await;
    assert!(all.contains("cancelled"), "{all}");
    let (r, _) = cli(&rt.home, &["tasks", "show", "nonsense"], "").await;
    assert_eq!(r.unwrap_err().code, EXIT_USAGE);
    rt.stop().await;
}

fn ask_action(rt: &Rt, chum: &ChumId, id: &str, task: &TaskId) -> Action {
    let content = ActionContent {
        tool: ToolName::new("files.create").unwrap(),
        account: None,
        destination: Some("/home/u/q3.xlsx".into()),
        payload: json!({"path": "/home/u/q3.xlsx"}),
    };
    let bytes = canonical_json(&serde_json::to_value(payload_document(&content)).unwrap());
    let meta = ArtifactMetadata {
        media_type: MediaType::new("application/json").unwrap(),
        provenance: serde_json::from_value(json!({"inputs": [], "tainted": false})).unwrap(),
        created_at: rt.daemon.clock.now(),
    };
    rt.daemon
        .repos
        .artifacts
        .put(chum, bytes.as_bytes(), &meta)
        .unwrap();
    let now = rt.daemon.clock.now();
    let a: Action = serde_json::from_value(json!({"id": id, "chumId": chum, "taskId": task,
        "sessionId": "ses_000009", "tool": "files.create", "effectClass": "external.reversible",
        "destination": "/home/u/q3.xlsx", "payloadHash": payload_hash(&content),
        "idempotencyKey": format!("openchums-{id}"), "state": "awaiting_approval", "tainted": true,
        "createdAt": now, "updatedAt": now}))
    .unwrap();
    rt.daemon.repos.actions.insert(&a).unwrap();
    a
}

#[tokio::test]
async fn approve_shows_the_card_and_binds_the_payload_hash() {
    let rt = runtime(say("ok")).await;
    let chum = rt.with_chum().await;
    let t = rt.task(&chum, "task_000004", TaskState::WaitingApproval);
    let a = ask_action(&rt, &chum, "act_000004", &t.id);
    ask_action(&rt, &chum, "act_000005", &t.id);
    let list = ok(&rt.home, &["approve"]).await;
    assert!(
        list.starts_with("act_000004  files.create → /home/u/q3.xlsx  task task_000004  [tainted]\n"),
        "{list}"
    );
    // The card shows what the approval covers; declining the prompt changes nothing.
    let (r, card) = cli(&rt.home, &["approve", "act_000004"], "n\n").await;
    r.unwrap();
    assert!(
        card.contains(&format!("payload hash: {}", a.payload_hash)),
        "{card}"
    );
    assert!(card.contains("tainted: yes"), "{card}");
    assert!(card.contains("\"path\": \"/home/u/q3.xlsx\""), "{card}");
    assert!(card.ends_with("Not approved.\n"), "{card}");
    let id = ActionId::new("act_000004").unwrap();
    assert_eq!(
        rt.daemon.repos.actions.get(&id).unwrap().unwrap().state,
        ActionState::AwaitingApproval
    );
    let approved = ok(&rt.home, &["approve", "act_000004", "--yes"]).await;
    assert!(
        approved.ends_with("Approved act_000004: approved.\n"),
        "{approved}"
    );
    let stored = rt.daemon.repos.actions.get(&id).unwrap().unwrap();
    assert_eq!(stored.approval.unwrap().payload_hash, a.payload_hash);
    let denied = ok(&rt.home, &["approve", "act_000005", "--deny"]).await;
    assert_eq!(denied, "Denied act_000005.\n");
    assert_eq!(
        ok(&rt.home, &["approve"]).await,
        "Nothing is waiting for approval.\n"
    );
    rt.stop().await;
}

#[tokio::test]
async fn grants_are_created_listed_and_revoked() {
    let rt = runtime(say("ok")).await;
    rt.with_chum().await;
    let created = ok(
        &rt.home,
        &[
            "grants",
            "create",
            "--tool",
            "mail.send",
            "--ceiling",
            "external.irreversible",
            "--dest",
            "boss@example.test",
            "--days",
            "7",
            "--daily",
            "3",
        ],
    )
    .await;
    assert!(
        created.contains("mail.send up to external.irreversible, 3 a day"),
        "{created}"
    );
    let id = created
        .trim_start_matches("Granted ")
        .split(':')
        .next()
        .unwrap()
        .to_owned();
    let list = ok(&rt.home, &["grants"]).await;
    assert!(
        list.contains(&id) && list.contains("to boss@example.test"),
        "{list}"
    );
    // An irreversible grant without destinations is refused by the runtime.
    let (r, _) = cli(
        &rt.home,
        &[
            "grants",
            "create",
            "--tool",
            "mail.send",
            "--ceiling",
            "external.irreversible",
        ],
        "",
    )
    .await;
    assert!(r.unwrap_err().message.contains("exact destinations"));
    assert_eq!(
        ok(&rt.home, &["grants", "revoke", &id]).await,
        format!("Revoked {id}.\n")
    );
    assert_eq!(ok(&rt.home, &["grants"]).await, "No grants.\n");
    rt.stop().await;
}

fn package(root: &Path, version: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let dir = root.join(format!("notes-{version}"));
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let manifest = json!({"manifestVersion": 1, "id": "notes", "name": "Notes", "publisher": "Tests",
        "version": version, "runtime": ">=0.1.0, <0.2.0", "roles": ["capability"],
        "launch": {"transport": "stdio", "command": "./bin/server"},
        "tools": [{"name": "write", "effect": "external.reversible"}],
        "config": [{"key": "token", "label": "Token", "type": "secret", "required": true}]});
    std::fs::write(dir.join("connector.json"), manifest.to_string()).unwrap();
    std::fs::write(dir.join("bin/server"), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(dir.join("bin/server"), std::fs::Permissions::from_mode(0o755)).unwrap();
    dir.display().to_string()
}

#[tokio::test]
async fn connectors_are_installed_configured_enabled_updated_and_removed() {
    let rt = runtime(say("ok")).await;
    let src = rt.temp.path().join("packages");
    let installed = ok(
        &rt.home,
        &["connectors", "install", &package(&src, "0.1.0"), "--untrusted"],
    )
    .await;
    assert!(
        installed.contains("notes 0.1.0  validated  untrusted"),
        "{installed}"
    );
    let id = installed.split_whitespace().next().unwrap().to_owned();
    let configured = ok(
        &rt.home,
        &["connectors", "configure", &id, "token=notes-secret-55"],
    )
    .await;
    assert!(configured.contains("configured"), "{configured}");
    // Untrusted: refused until the user allows it explicitly.
    let (r, _) = cli(&rt.home, &["connectors", "enable", &id], "").await;
    assert!(r.unwrap_err().message.contains("untrusted"));
    let enabled = ok(&rt.home, &["connectors", "enable", &id, "--allow-untrusted"]).await;
    assert!(enabled.contains("degraded"), "{enabled}");
    let list = ok(&rt.home, &["connectors"]).await;
    assert!(list.contains("notes 0.1.0  degraded"), "{list}");
    assert!(!list.contains("notes-secret-55"));
    let classified = ok(
        &rt.home,
        &["connectors", "classify", &id, "notes.archive", "read"],
    )
    .await;
    assert!(classified.contains(&id), "{classified}");
    // A running connector's update waits for the user's decision on the exact package.
    let next = package(&src, "0.1.1");
    let (r, _) = cli(&rt.home, &["connectors", "update", &id, &next], "").await;
    let message = r.unwrap_err().message;
    let hash = message
        .rsplit("--hash ")
        .next()
        .unwrap()
        .trim_end_matches('.')
        .to_owned();
    assert_eq!(hash.len(), 64, "{message}");
    let updated = ok(&rt.home, &["connectors", "update", &id, &next, "--hash", &hash]).await;
    assert!(updated.contains("notes 0.1.1"), "{updated}");
    assert!(
        ok(&rt.home, &["connectors", "disable", &id])
            .await
            .contains("disabled")
    );
    assert!(
        ok(&rt.home, &["connectors", "remove", &id])
            .await
            .contains("removed")
    );
    rt.stop().await;
}

#[tokio::test]
async fn skills_are_listed_shown_and_retired() {
    let rt = runtime(say("ok")).await;
    let chum = rt.with_chum().await;
    let files =
        std::collections::BTreeMap::from([("SKILL.md".to_owned(), b"# Totals\nAdd column C.\n".to_vec())]);
    let meta: SkillMeta = serde_json::from_value(json!({"description": "Add up the totals", "inputs": [],
        "outputs": [], "checks": [{"name": "sum", "description": "The sum matches"}], "neededTools": [],
        "statusHistory": [], "provenance": []}))
    .unwrap();
    let skill: SkillVersion = serde_json::from_value(json!({"chumId": chum, "name": "totals", "version": 1,
        "contentHash": openchums_store::skill_content_hash(&meta, &files).unwrap(), "status": "provisional",
        "meta": meta, "createdAt": rt.daemon.clock.now()}))
    .unwrap();
    rt.daemon.repos.skills.put(&skill, &files).unwrap();
    assert_eq!(
        ok(&rt.home, &["skills"]).await,
        "totals@1  provisional  Add up the totals\n"
    );
    let shown = ok(&rt.home, &["skills", "show", "totals", "1"]).await;
    assert!(shown.contains("Before it can be verified:"), "{shown}");
    assert!(shown.contains("Add column C."), "{shown}");
    let (r, _) = cli(&rt.home, &["skills", "confirm", "totals", "1"], "").await;
    assert!(r.unwrap_err().message.contains("not ready"));
    assert_eq!(
        ok(&rt.home, &["skills", "retire", "totals", "1"]).await,
        "totals@1 is retired.\n"
    );
    rt.stop().await;
}

#[tokio::test]
async fn usage_reports_totals_and_unmeasured_counters() {
    let rt = runtime(say("ok")).await;
    let chum = rt.with_chum().await;
    let u: UsageRecord = serde_json::from_value(json!({"turnId": "turn_000001", "sessionId": "ses_000001",
        "chumId": chum, "category": "execution", "family": "luna", "modelId": "gpt-6-luna", "effort": "medium",
        "inputTokens": {"availability": "provider", "value": 900},
        "outputTokens": {"availability": "estimated", "value": 40},
        "cacheReadTokens": {"availability": "unavailable"},
        "cacheWriteTokens": {"availability": "unavailable"},
        "reasoningTokens": {"availability": "provider", "value": 5}, "recordedAt": rt.daemon.clock.now()}))
    .unwrap();
    rt.daemon.repos.usage.insert(&u).unwrap();
    let out = ok(&rt.home, &["usage", "--chum", "Ledger"]).await;
    assert!(
        out.starts_with("Turns: 1\nTokens: 940 (reasoning 5, cache reads 0)\n"),
        "{out}"
    );
    assert!(
        out.contains("unmeasured, not zero): cacheReadTokens, cacheWriteTokens"),
        "{out}"
    );
    assert!(out.contains("local estimates"), "{out}");
    // S-092: per category, model and effort, each counter with how it was measured.
    assert!(
        out.contains(
            "  execution gpt-6-luna medium: 1 turns (0 cold), 940 tokens: uncached input 900, cache reads unmeasured, \
             cache writes unmeasured, output 40 (estimated in 1 turns) (reasoning 5)\n"
        ),
        "{out}"
    );
    assert!(
        out.contains("Subscription quota: not reported by the provider."),
        "{out}"
    );
    assert!(
        out.ends_with("subscription use is shown only as the provider reports it.\n"),
        "{out}"
    );
    rt.stop().await;
}

#[tokio::test]
async fn usage_compares_routine_and_specialist_runs_and_shows_the_reported_quota_without_prices() {
    let rt = runtime(say("ok")).await;
    let chum = rt.with_chum().await;
    let now = rt.daemon.clock.now();
    let turn = |n: u32,
                family: &str,
                model: &str,
                effort: &str,
                input: u64,
                cached: u64,
                extra: serde_json::Value| {
        let mut v = json!({"turnId": format!("turn_{n:06}"), "sessionId": "ses_000001", "chumId": chum,
            "category": "execution", "family": family, "modelId": model, "effort": effort,
            "inputTokens": {"availability": "provider", "value": input - cached},
            "outputTokens": {"availability": "provider", "value": 50},
            "cacheReadTokens": {"availability": "provider", "value": cached},
            "cacheWriteTokens": {"availability": "unavailable"},
            "reasoningTokens": {"availability": "provider", "value": 7}, "recordedAt": now});
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value::<UsageRecord>(v).unwrap()
    };
    let quota = json!({"servedModelId": "gpt-6-luna-2026-11", "quotaSnapshot": {"limits": [{"limitId": "codex",
        "primary": {"usedPercent": 12.5, "windowMinutes": 300, "resetsAt": 1_795_000_000_000u64}}]}});
    for r in [
        turn(
            1,
            "luna",
            "gpt-6-luna",
            "medium",
            2000,
            0,
            json!({"cacheBoundary": "new_continuation"}),
        ),
        turn(2, "luna", "gpt-6-luna", "medium", 2000, 1536, quota),
        turn(
            3,
            "terra",
            "gpt-6.1-terra",
            "high",
            3000,
            0,
            json!({"cacheBoundary": "new_continuation"}),
        ),
    ] {
        rt.daemon.repos.usage.insert(&r).unwrap();
    }
    let out = ok(&rt.home, &["usage"]).await;
    assert!(
        out.starts_with("Turns: 3\nTokens: 7150 (reasoning 21, cache reads 1536)\n"),
        "{out}"
    );
    assert!(
        out.contains(
            "  execution gpt-6-luna medium: 2 turns (1 cold), 4100 tokens: uncached input 2464, cache reads 1536, \
             cache writes unmeasured, output 100 (reasoning 14); served as gpt-6-luna-2026-11\n"
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "  execution gpt-6.1-terra high: 1 turns (1 cold), 3050 tokens: uncached input 3000, cache reads 0, \
             cache writes unmeasured, output 50 (reasoning 7)\n"
        ),
        "{out}"
    );
    let quota_line = out
        .lines()
        .find(|l| l.starts_with("Subscription quota as the provider reported it at "))
        .expect(&out);
    assert!(
        quota_line
            .ends_with(": codex primary 12.5% used of a 300-minute window, resets at 2026-11-18T11:06:40Z"),
        "{out}"
    );
    // No API-price figure is presented as subscription spending or savings (§15.2).
    for word in ["$", "USD", "price:", "saved", "savings of", "cost"] {
        assert!(!out.contains(word), "{word} in {out}");
    }
    rt.stop().await;
}

#[tokio::test]
async fn doctor_prints_every_health_check() {
    let rt = runtime(say("ok")).await;
    let (r, out) = cli(&rt.home, &["doctor"], "").await;
    for name in [
        "engine",
        "auth",
        "models",
        "cache",
        "secrets",
        "connectors",
        "store",
        "clock",
    ] {
        assert!(out.contains(&format!("{name}: ")), "{out}");
    }
    assert!(out.contains("store: ok"), "{out}");
    // Which secret store is open, and what protects it (ADR-0046).
    assert!(
        out.contains("secrets: ok — Secrets are in an encrypted file protected by your passphrase."),
        "{out}"
    );
    assert!(out.contains("cache: unsupported"), "{out}");
    // The exit status follows the checks: only a failing one fails the command.
    assert_eq!(r.is_err(), out.contains(": fail —"), "{out}");
    let (bad, _) = cli(&rt.home, &["frobnicate"], "").await;
    assert_eq!(bad.unwrap_err().code, EXIT_USAGE);
    rt.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn signin_prints_the_code_waits_for_approval_and_signout_forgets() {
    use openchums_testkit::bridge::*;
    let responses =
        SyntheticResponses::start(Arc::new(|_: &serde_json::Value| Reply::Events(answer("ok")))).await;
    let (temp, home) = temp_home();
    ok(&home, &["init"]).await;
    let program = synthetic_bridge();
    let mut config = std::fs::read_to_string(home.join("config.toml")).unwrap();
    config.push_str(&format!(
        "\n[engine]\nbridge = {:?}\n",
        program.display().to_string()
    ));
    std::fs::write(home.join("config.toml"), config).unwrap();
    let mut o = options(temp.path(), &home, None);
    o.bridge_args = vec!["--synthetic-account".into(), responses.addr.to_string().into()];
    let daemon = Daemon::start(o).await.unwrap_or_else(|e| panic!("{}", e.message));
    let (failed, report) = cli(&home, &["doctor"], "").await;
    assert!(failed.is_err() && report.contains("auth: fail"), "{report}");
    let out = ok(&home, &["signin"]).await;
    assert!(
        out.contains(SYNTHETIC_USER_CODE) && out.contains("/codex/device"),
        "{out}"
    );
    assert!(out.trim_end().ends_with("Signed in."), "{out}");
    let out = ok(&home, &["doctor"]).await;
    assert!(out.contains("auth: ok"), "{out}");
    assert_eq!(ok(&home, &["signout"]).await, "Signed out of ChatGPT.\n");
    let (_, report) = cli(&home, &["doctor"], "").await;
    assert!(report.contains("auth: fail"), "{report}");
    daemon.shutdown().await;
}
