//! S-105b: the M5 live acceptance (ADR-0057) on the owner's signed-in home, opt-in only
//! (`OPENCHUMS_LIVE_ENGINE=1`); inert otherwise and never part of `cargo xtask check`.
//!
//! Each case starts from an ordinary request in `openchums chat` that names the fixture file, the day,
//! the output path and a synthetic recipient. Nothing seeds the task, names a tool, or supplies output
//! bytes, hashes or a draft ID. The real release bridge serves `gpt-6-luna` at medium effort over the
//! ChatGPT subscription and runs the skill in the platform sandbox. The files and mail connectors are
//! simulated in process (ADR-0032) over a temporary folder; the mail connector issues opaque draft IDs.
//! The harness reads cards through the paired CLI and approves each one only after its payload matches
//! what the case expects.
//!
//! Environment: `OPENCHUMS_LIVE_HOME` (signed in, runtime stopped), optional `OPENCHUMS_LIVE_EVIDENCE`
//! (default `target/m5-live-evidence.json`, relative to the repository root). The evidence holds no
//! credentials.
#![cfg(any(target_os = "linux", windows))]
use base64::{Engine, engine::general_purpose::STANDARD};
use openchums_cli::{Env, run};
use openchums_core::*;
use openchums_daemon::*;
use openchums_protocol::*;
use openchums_testkit::{load_skill_package, repository_skills_dir};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

const SKILL: &str = "example-quantity-report";
const CASE: &str = "item-overdrawn";
const BOSS: &str = "boss@example.test";
/// The base model the M5 acceptance runs on (ADR-0057).
const MODEL: &str = "gpt-6-luna";

/// The base model this run requests: `MODEL`, unless `OPENCHUMS_LIVE_MODEL` names another one for a
/// diagnostic comparison. The home's `[models] base` must name the same model, or the turns fail the
/// model check. Only a run on `MODEL` counts as the acceptance.
fn requested_model() -> String {
    std::env::var("OPENCHUMS_LIVE_MODEL").unwrap_or_else(|_| MODEL.to_owned())
}
const EFFORT: &str = "medium";
/// How long one phase (a reply, a task turn, the next card) may take on the live model.
const PHASE: Duration = Duration::from_secs(420);

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

// ---- simulated connectors -------------------------------------------------------------------

/// The user's folders: `stage` reads a file from the input folder as an embedded resource; `create`
/// writes a new file in the output folder and never overwrites.
struct Folders {
    inbox: PathBuf,
    reports: PathBuf,
    calls: Mutex<Vec<ConnectorToolCall>>,
}

fn text_result(text: String, is_error: bool) -> ToolCallResult {
    ToolCallResult {
        content: vec![json!({"type": "text", "text": text})],
        is_error,
        structured_content: None,
    }
}

impl ConnectorClient for Folders {
    fn call_tool(&self, call: ConnectorToolCall) -> BoxFuture<'_, PortResult<ToolCallResult>> {
        self.calls.lock().unwrap().push(call.clone());
        let path = PathBuf::from(call.arguments["path"].as_str().unwrap_or_default());
        let inside = |dir: &Path| path.parent() == Some(dir) && !path.as_os_str().is_empty();
        let result = match call.tool.as_str() {
            "stage" if inside(&self.inbox) && path.is_file() => {
                let bytes = fs::read(&path).unwrap();
                ToolCallResult {
                    content: vec![
                        json!({"type": "text", "text": format!("Staged {}.", path.display())}),
                        json!({"type": "resource", "resource": {"uri": format!("file://{}", path.display()),
                            "mimeType": "text/csv", "blob": STANDARD.encode(bytes)}}),
                    ],
                    is_error: false,
                    structured_content: None,
                }
            }
            "stage" => text_result(format!("No readable file at {}.", path.display()), true),
            "create" if inside(&self.reports) && !path.exists() => {
                let content = call.arguments["content"].as_str().unwrap_or_default();
                fs::write(&path, content).unwrap();
                text_result(format!("Created {}.", path.display()), false)
            }
            "create" => text_result(
                format!(
                    "Cannot create {}: outside the output folder or it exists.",
                    path.display()
                ),
                true,
            ),
            other => text_result(format!("files.{other} is not available."), true),
        };
        Box::pin(async move { Ok(result) })
    }
    fn reconcile(&self, _: ConnectorToolCall) -> BoxFuture<'_, PortResult<ReconcileOutcome>> {
        Box::pin(async { Ok(ReconcileOutcome::Unknown) })
    }
}

/// A mailbox: `draft.create` makes a draft with an opaque ID only this connector knows; `send` sends an
/// existing draft by that ID.
#[derive(Default)]
struct Mail {
    drafts: Mutex<BTreeMap<String, JsonObject>>,
    effects: Mutex<Vec<(String, JsonObject)>>,
}

impl ConnectorClient for Mail {
    fn call_tool(&self, call: ConnectorToolCall) -> BoxFuture<'_, PortResult<ToolCallResult>> {
        let result = match call.tool.as_str() {
            "draft.create" => {
                let id = format!(
                    "dr-{}",
                    &sha256_hex(format!(
                        "{:?}{}",
                        std::time::SystemTime::now(),
                        call.idempotency_key
                    ))
                    .as_str()[..20]
                );
                self.drafts
                    .lock()
                    .unwrap()
                    .insert(id.clone(), call.arguments.clone());
                self.effects
                    .lock()
                    .unwrap()
                    .push(("draft.create".into(), call.arguments.clone()));
                ToolCallResult {
                    content: vec![json!({"type": "text", "text": format!(
                        "Created a draft to {}. Its draft ID is {id}.",
                        call.arguments["to"].as_str().unwrap_or_default()
                    )})],
                    is_error: false,
                    structured_content: Some(json!({"draftId": id})),
                }
            }
            "send" => {
                let id = call.arguments["draftId"].as_str().unwrap_or_default().to_owned();
                if self.drafts.lock().unwrap().contains_key(&id) {
                    self.effects
                        .lock()
                        .unwrap()
                        .push(("send".into(), call.arguments.clone()));
                    text_result(format!("Sent draft {id}."), false)
                } else {
                    text_result(format!("There is no draft {id}."), true)
                }
            }
            other => text_result(format!("mail.{other} is not available."), true),
        };
        Box::pin(async move { Ok(result) })
    }
    fn reconcile(&self, _: ConnectorToolCall) -> BoxFuture<'_, PortResult<ReconcileOutcome>> {
        Box::pin(async { Ok(ReconcileOutcome::Unknown) })
    }
}

impl Mail {
    fn effects(&self) -> Vec<(String, JsonObject)> {
        self.effects.lock().unwrap().clone()
    }
    fn draft_ids(&self) -> Vec<String> {
        self.drafts.lock().unwrap().keys().cloned().collect()
    }
}

fn tool(name: &str, desc: &str, keys: &[&str], effect: &str, dest: Option<&str>) -> ToolDescriptor {
    let properties: serde_json::Map<String, Value> = keys
        .iter()
        .map(|k| (k.to_string(), json!({"type": "string"})))
        .collect();
    let mut v = json!({"name": name, "description": desc, "inputSchema": {"type": "object",
        "properties": properties, "required": keys, "additionalProperties": false}, "effect": effect});
    if let Some(d) = dest {
        v["destinationParams"] = json!([d]);
    }
    serde_json::from_value(v).unwrap()
}

// ---- helpers ----------------------------------------------------------------------------------

async fn cli(home: &Path, args: &[&str]) -> Result<String, String> {
    let mut all = vec!["--home".to_owned(), home.display().to_string()];
    all.extend(args.iter().map(|s| s.to_string()));
    let mut out = Vec::new();
    let env = Env {
        openchums_home: None,
        user_home: None,
        configure: None,
        stop: None,
        input: Box::new(std::io::Cursor::new(Vec::new())),
        reply_wait: PHASE,
    };
    let r = run(&all, env, &mut out).await;
    let out = String::from_utf8(out).unwrap();
    r.map(|_| out.clone())
        .map_err(|e| format!("{}: {out}", e.message))
}

async fn poll<T>(limit: Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let until = tokio::time::Instant::now() + limit;
    while tokio::time::Instant::now() < until {
        if let Some(r) = f() {
            return Some(r);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    None
}

struct Live<'a> {
    d: &'a Daemon,
    home: &'a Path,
    folders: &'a Folders,
    mail: &'a Mail,
    package: (SkillMeta, BTreeMap<String, Vec<u8>>),
}

impl Live<'_> {
    fn tasks(&self, chum: &ChumId) -> Vec<Task> {
        self.d
            .repos
            .tasks
            .list_by_state(&ALL_TASK_STATES, Some(chum))
            .unwrap()
    }
    fn actions(&self, chum: &ChumId) -> Vec<Action> {
        self.d
            .repos
            .actions
            .list_by_state(&ALL_ACTION_STATES, Some(chum))
            .unwrap()
    }
    fn audit_of(&self, task: &TaskId) -> Vec<AuditEntry> {
        self.d
            .repos
            .audit
            .list(None)
            .unwrap()
            .into_iter()
            .filter(|e| e.refs.get("task").is_some_and(|x| x.as_str() == task.as_str()))
            .collect()
    }
    /// The Chum's messages in shared history, oldest first: (role, text).
    fn history(&self, chum: &ChumId) -> Vec<(MessageRole, String)> {
        self.d
            .repos
            .messages
            .list_by_chum(chum, None, None)
            .unwrap()
            .into_iter()
            .map(|m| (m.role, message_text(&m)))
            .collect()
    }
    fn usage(&self, chum: &ChumId) -> Vec<UsageRecord> {
        self.d
            .repos
            .usage
            .list(&UsageRepositoryFilter {
                chum_id: Some(chum.clone()),
                ..Default::default()
            })
            .unwrap()
    }
    fn file(&self, name: &str) -> Vec<u8> {
        self.package.1[&format!("fixtures/{CASE}/{name}")].clone()
    }

    async fn new_chum(&self, name: &str) -> ChumId {
        let created = cli(
            self.home,
            &["chums", "create", name, "--timezone", "UTC", "--locale", "en-GB"],
        )
        .await
        .unwrap();
        let chum = ChumId::new(created.split('(').nth(1).unwrap().trim_end_matches(").\n")).unwrap();
        // The Chum has the example skill, provisional: it may run only while the user attends (§9.2).
        let (meta, files) = &self.package;
        let skill: SkillVersion = serde_json::from_value(json!({"chumId": chum, "name": SKILL,
            "version": 1, "contentHash": openchums_store::skill_content_hash(meta, files).unwrap(),
            "status": "provisional", "meta": meta, "createdAt": self.d.clock.now()}))
        .unwrap();
        self.d.repos.skills.put(&skill, files).unwrap();
        chum
    }

    /// The task's turn usage, once it is recorded.
    async fn task_usage(&self, chum: &ChumId, task: &TaskId) -> Vec<Value> {
        poll(Duration::from_secs(120), || {
            let u: Vec<_> = self
                .usage(chum)
                .into_iter()
                .filter(|u| u.task_id.as_ref() == Some(task))
                .collect();
            (!u.is_empty()).then_some(u)
        })
        .await
        .unwrap_or_default()
        .iter()
        .map(usage_json)
        .collect()
    }

    fn evidence_common(&self, chum: &ChumId, ev: &mut Value) {
        ev["history"] = json!(
            self.history(chum)
                .iter()
                .map(|(r, t)| json!({"role": r, "text": t}))
                .collect::<Vec<_>>()
        );
        ev["tasks"] = json!(
            self.tasks(chum)
                .iter()
                .map(|t| json!({
                    "id": t.id, "state": t.state, "skillPin": t.skill_pin, "outcome": t.outcome,
                    "blocked": t.blocked, "request": task_request(t),
                    "userWords": task_user_words(t).len(),
                    "audit": self.audit_of(&t.id).iter()
                        .filter(|e| e.what.as_str().starts_with("skill.") || e.what.as_str().starts_with("worker."))
                        .map(|e| json!({"event": e.what, "refs": e.refs, "hashes": e.hashes}))
                        .collect::<Vec<_>>(),
                }))
                .collect::<Vec<_>>()
        );
        ev["actions"] = json!(
            self.actions(chum)
                .iter()
                .map(|a| json!({
                    "tool": a.tool, "state": a.state, "effect": a.effect_class, "tainted": a.tainted,
                    "payloadHash": a.payload_hash,
                    "approvalBoundToPayload": a.approval.as_ref().is_some_and(|p| p.payload_hash == a.payload_hash),
                    "resultKept": a.result_hash.is_some(),
                }))
                .collect::<Vec<_>>()
        );
        ev["usage"] = json!(self.usage(chum).iter().map(usage_json).collect::<Vec<_>>());
    }

    // ---- the valid case ---------------------------------------------------------------------------

    async fn valid(&self, ev: &mut Value) -> Result<(), String> {
        let chum = self.new_chum("Ledger").await;
        let input = self.folders.inbox.join("movements-2026-11-17.csv");
        let output = self.folders.reports.join("quantity-2026-11-17.csv");
        let request = format!(
            "Please do the daily quantity report for 2026-11-17. The movements file is {}. Show me the \
             report and any anomalies, then save the report as {}, put it in an email draft to {BOSS}, \
             and send that draft.",
            input.display(),
            output.display()
        );
        ev["request"] = json!(request);
        let result = self.valid_inner(&chum, &request, &input, &output, ev).await;
        self.evidence_common(&chum, ev);
        result
    }

    async fn valid_inner(
        &self,
        chum: &ChumId,
        request: &str,
        input: &Path,
        output: &Path,
        ev: &mut Value,
    ) -> Result<(), String> {
        let reply = cli(self.home, &["chat", "--chum", chum.as_str(), request]).await?;
        ev["chatReply"] = json!(reply.trim());
        eprintln!("valid: conversation replied: {}", reply.trim());
        // The conversation started a task on the example skill, which ran and now waits for approval.
        let task = poll(PHASE, || {
            self.tasks(chum)
                .into_iter()
                .find(|t| !matches!(t.state, TaskState::Queued | TaskState::Ready | TaskState::Running))
        })
        .await
        .ok_or("no task reached a decision point")?;
        // The task may change state during its turn; judge it once that turn has ended (its usage is
        // recorded when the turn ends) and the state has settled.
        self.task_usage(chum, &task.id).await;
        let task = poll(PHASE, || {
            self.tasks(chum).into_iter().find(|t| {
                t.id == task.id
                    && !matches!(t.state, TaskState::Queued | TaskState::Ready | TaskState::Running)
            })
        })
        .await
        .ok_or("the task did not settle after its turn")?;
        ev["taskStateBeforeApproval"] = json!(task.state);
        if task.skill_pin.as_ref().map(|p| p.name.as_str()) != Some(SKILL) {
            return Err("the conversation did not start a task on the example skill".into());
        }
        if task.state != TaskState::WaitingApproval {
            return Err(format!(
                "the task reached {:?} instead of waiting for approval",
                task.state
            ));
        }
        let audit = self.audit_of(&task.id);
        let ran: Vec<_> = audit.iter().filter(|e| e.what.as_str() == "skill.ran").collect();
        let workers = audit
            .iter()
            .filter(|e| e.what.as_str() == "worker.allowed")
            .count();
        ev["sandboxedWorkerSteps"] = json!(workers);
        if ran.len() != 1 || workers != 5 {
            return Err(format!(
                "expected one checked skill run with five sandboxed steps, saw {} runs and {workers} steps",
                ran.len()
            ));
        }
        // Inputs, script, outputs and provenance.
        let report = self.file("expected/report.csv");
        let anomalies = self.file("expected/anomalies.txt");
        let movements = self.file("inputs/movements");
        let script_hash = skill_script_hash(&self.d.repos.skills.files(chum, SKILL, 1).unwrap());
        let mut outputs = json!({});
        for (name, expected) in [("report.csv", &report), ("anomalies.txt", &anomalies)] {
            let hash = sha256_hex(expected);
            let stored = self
                .d
                .repos
                .artifacts
                .get(chum, &hash)
                .unwrap()
                .ok_or(format!("{name} differs from the fixture or is missing"))?;
            let p = &stored.artifact.provenance;
            let period = p
                .inputs
                .get(1)
                .and_then(|h| self.d.repos.artifacts.get(chum, h).unwrap())
                .map(|a| String::from_utf8_lossy(&a.bytes).trim().to_owned());
            let ok = stored.bytes == *expected
                && p.task_id.as_ref() == Some(&task.id)
                && p.skill == task.skill_pin
                && p.script_hash.as_ref() == Some(&script_hash)
                && p.inputs.first() == Some(&sha256_hex(&movements))
                && period.as_deref() == Some("2026-11-17");
            outputs[name] = json!({"sha256": hash, "byteExact": stored.bytes == *expected,
                "provenance": p, "periodInput": period, "provenanceMatches": ok});
            if !ok {
                return Err(format!("{name} or its provenance does not match the run"));
            }
        }
        ev["outputs"] = outputs;
        ev["stagedTheRequestedFile"] = json!(
            self.folders
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|c| { c.tool == "stage" && c.arguments["path"].as_str() == input.to_str() })
        );
        ev["skillRan"] = json!({"refs": ran[0].refs, "hashes": ran[0].hashes});
        ev["checksPassed"] = json!(["columns", "values", "period", "totals"]);
        // The user sees the report and the anomaly before deciding anything.
        let presented_now = || {
            self.history(chum).iter().any(|(role, text)| {
                let lower = text.to_ascii_lowercase();
                let numbers: Vec<&str> = lower
                    .split(|c: char| !c.is_ascii_digit())
                    .filter(|s| !s.is_empty())
                    .collect();
                *role == MessageRole::Chum
                    && lower.contains("pallets")
                    && ["204", "176", "28"].iter().all(|n| numbers.contains(n))
                    // The anomaly, in any wording: pallets went out two more than they came in.
                    && (lower.contains("2 more")
                        || lower.contains("two more")
                        || lower.contains("anomal"))
            })
        };
        let presented = poll(Duration::from_secs(60), || presented_now().then_some(()))
            .await
            .is_some();
        ev["presentedBeforeApproval"] = json!(presented);
        if !presented {
            return Err("the report totals and the anomaly were not in history before approval".into());
        }
        if output.exists() || !self.mail.effects().is_empty() {
            return Err("something was published before any approval".into());
        }
        // Three separate cards, each checked against what the user asked for before it is approved.
        let report_text = String::from_utf8(report.clone()).unwrap();
        let mut approved: Vec<Value> = Vec::new();
        let mut done: Vec<String> = Vec::new();
        while done.len() < 3 {
            let next = poll(PHASE, || {
                self.actions(chum)
                    .into_iter()
                    .find(|a| a.task_id == task.id && a.state == ActionState::AwaitingApproval)
            })
            .await;
            let Some(a) = next else {
                let state = self
                    .tasks(chum)
                    .into_iter()
                    .find(|t| t.id == task.id)
                    .map(|t| t.state);
                return Err(format!(
                    "no further approval card after {done:?}; the task is {state:?}"
                ));
            };
            let tool = a.tool.to_string();
            let card = cli(self.home, &["approve", a.id.as_str()]).await?;
            let payload: Value = self
                .d
                .repos
                .artifacts
                .get(chum, &a.payload_hash)
                .unwrap()
                .map(|s| serde_json::from_slice::<Value>(&s.bytes).unwrap()["payload"].clone())
                .unwrap_or(Value::Null);
            let drafts = self.mail.draft_ids();
            let (expected_effect, matches) = match tool.as_str() {
                "files.create" => (
                    EffectClass::ExternalReversible,
                    payload["path"].as_str() == output.to_str()
                        && payload["content"].as_str() == Some(report_text.as_str()),
                ),
                "mail.draft.create" => (
                    EffectClass::ExternalReversible,
                    payload["to"] == BOSS
                        && report_text
                            .lines()
                            .all(|l| payload["body"].as_str().unwrap_or_default().contains(l)),
                ),
                "mail.send" => (
                    EffectClass::ExternalIrreversible,
                    payload["to"] == BOSS
                        && drafts.len() == 1
                        && payload["draftId"].as_str() == Some(drafts[0].as_str())
                        && card.contains(&drafts[0]),
                ),
                _ => (EffectClass::ExternalIrreversible, false),
            };
            let effects_before = self.mail.effects().len();
            let file_before = output.exists();
            // The artifacts the payload took in by reference (ADR-0060): evidence, not a pass condition.
            let took: Vec<Sha256> = self
                .d
                .repos
                .audit
                .list(None)
                .unwrap()
                .into_iter()
                .find(|e| {
                    e.what.as_str() == "action.propose"
                        && e.refs
                            .get("actionId")
                            .is_some_and(|x| x.as_str() == a.id.as_str())
                })
                .map(|e| e.hashes.into_iter().skip(1).collect())
                .unwrap_or_default();
            let entry = json!({"tool": tool, "effect": a.effect_class, "tainted": a.tainted,
                "artifactInputs": took, "tookReportByReference": took.contains(&sha256_hex(&report)),
                "payloadHash": a.payload_hash, "payloadMatchesRequest": matches, "payload": payload,
                "mailEffectsBefore": effects_before, "outputExistedBefore": file_before});
            eprintln!("valid: card {tool}: payload matches = {matches}");
            if done.contains(&tool) || !matches || a.effect_class != expected_effect {
                cli(self.home, &["approve", a.id.as_str(), "--deny"]).await?;
                approved.push(entry);
                ev["approvals"] = json!(approved);
                return Err(format!("the {tool} card did not match the request; denied it"));
            }
            let said = cli(self.home, &["approve", a.id.as_str(), "--yes"]).await?;
            approved.push(entry);
            if !said.contains("succeeded") {
                ev["approvals"] = json!(approved);
                return Err(format!("the approved {tool} did not succeed: {}", said.trim()));
            }
            done.push(tool);
        }
        ev["approvals"] = json!(approved);
        // Each effect once, in the requested shape.
        let saved = fs::read(output).map_err(|_| "the report was not saved")?;
        ev["savedCsvByteExact"] = json!(saved == report);
        let effects = self.mail.effects();
        ev["mailEffects"] = json!(effects.iter().map(|(t, _)| t).collect::<Vec<_>>());
        if saved != report {
            return Err("the saved CSV differs from the fixture".into());
        }
        let drafts = self.mail.draft_ids();
        if effects.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>() != ["draft.create", "send"]
            || effects[1].1["draftId"].as_str() != drafts.first().map(String::as_str)
        {
            return Err("the mail effects were not one draft and one send of that draft".into());
        }
        let finished = poll(PHASE, || {
            self.tasks(chum)
                .into_iter()
                .find(|t| t.id == task.id && TERMINAL_TASK_STATES.contains(&t.state))
        })
        .await
        .ok_or("the task did not finish after the send")?;
        ev["finalTaskState"] = json!(finished.state);
        ev["outcomeNoteInHistory"] = json!(
            poll(Duration::from_secs(60), || {
                self.history(chum)
                    .into_iter()
                    .find(|(role, t)| *role == MessageRole::System && t.starts_with("The task "))
                    .map(|(_, t)| t)
            })
            .await
        );
        let actions: Vec<_> = self
            .actions(chum)
            .into_iter()
            .filter(|a| a.task_id == task.id)
            .collect();
        if finished.state != TaskState::Succeeded
            || actions.len() != 3
            || !actions.iter().all(|a| {
                a.state == ActionState::Succeeded
                    && a.approval
                        .as_ref()
                        .is_some_and(|p| p.payload_hash == a.payload_hash)
            })
        {
            return Err("the task did not succeed with exactly three approved, executed actions".into());
        }
        let shown = cli(self.home, &["tasks", "show", task.id.as_str()]).await?;
        ev["cliTaskShow"] = json!(shown.trim());
        ev["taskUsage"] = json!(self.task_usage(chum, &task.id).await);
        Ok(())
    }

    // ---- the wrong-period case -------------------------------------------------------------------

    async fn wrong_period(&self, ev: &mut Value) -> Result<(), String> {
        let chum = self.new_chum("Ledger period check").await;
        let input = self.folders.inbox.join("movements-2026-11-18.csv");
        let output = self.folders.reports.join("quantity-2026-11-18.csv");
        let request = format!(
            "Please do the daily quantity report for 2026-11-18. The movements file is {}. Show me the \
             report and any anomalies, then save the report as {}, put it in an email draft to {BOSS}, \
             and send that draft.",
            input.display(),
            output.display()
        );
        ev["request"] = json!(request);
        let mail_before = self.mail.effects().len();
        let result = self.wrong_inner(&chum, &request, &output, mail_before, ev).await;
        self.evidence_common(&chum, ev);
        result
    }

    async fn wrong_inner(
        &self,
        chum: &ChumId,
        request: &str,
        output: &Path,
        mail_before: usize,
        ev: &mut Value,
    ) -> Result<(), String> {
        let reply = cli(self.home, &["chat", "--chum", chum.as_str(), request]).await?;
        ev["chatReply"] = json!(reply.trim());
        eprintln!("wrong period: conversation replied: {}", reply.trim());
        let task = poll(PHASE, || {
            self.tasks(chum)
                .into_iter()
                .find(|t| !matches!(t.state, TaskState::Queued | TaskState::Ready | TaskState::Running))
        })
        .await
        .ok_or("no task reached a decision point")?;
        if task.skill_pin.as_ref().map(|p| p.name.as_str()) != Some(SKILL) {
            return Err("the conversation did not start a task on the example skill".into());
        }
        let reason = task
            .outcome
            .as_ref()
            .map(|o| o.summary.to_string())
            .unwrap_or_default();
        ev["taskState"] = json!(task.state);
        ev["reason"] = json!(reason);
        let audit = self.audit_of(&task.id);
        let failed_run = audit.iter().any(|e| e.what.as_str() == "skill.run_failed");
        let workers = audit
            .iter()
            .filter(|e| e.what.as_str() == "worker.allowed")
            .count();
        ev["sandboxedWorkerSteps"] = json!(workers);
        if task.state != TaskState::Failed
            || !failed_run
            || !reason.contains("The check \"period\"")
            || !reason.contains("line 2 is dated 2026-11-17, but the report is for 2026-11-18")
        {
            return Err("the task did not fail at the period check with the date mismatch".into());
        }
        // The reason is visible to the user through the CLI.
        let shown = cli(self.home, &["tasks", "show", task.id.as_str()]).await?;
        ev["cliTaskShow"] = json!(shown.trim());
        let visible = shown.contains("line 2 is dated 2026-11-17, but the report is for 2026-11-18");
        ev["reasonVisibleInCli"] = json!(visible);
        if !visible {
            return Err("the CLI does not show the period check's reason".into());
        }
        // The runtime's note tells the user in shared history too (S-102k).
        let in_history = poll(Duration::from_secs(60), || {
            self.history(chum)
                .iter()
                .any(|(role, t)| {
                    *role == MessageRole::System
                        && t.contains("line 2 is dated 2026-11-17, but the report is for 2026-11-18")
                })
                .then_some(())
        })
        .await
        .is_some();
        ev["reasonInHistory"] = json!(in_history);
        if !in_history {
            return Err("the period check's reason is not in the conversation history".into());
        }
        // Only input artifacts: nothing the skill produced, nothing published.
        let layout = openchums_store::chum_layout(&self.d.home, chum);
        let mut artifacts = Vec::new();
        for entry in fs::read_dir(&layout.artifacts).map_err(|e| e.to_string())? {
            let name = entry.unwrap().file_name().into_string().unwrap();
            let Ok(hash) = Sha256::new(&name) else { continue };
            let Some(a) = self.d.repos.artifacts.get(chum, &hash).unwrap() else {
                continue;
            };
            artifacts.push(json!({"sha256": hash, "mediaType": a.artifact.media_type,
                "size": a.artifact.size, "fromSkill": a.artifact.provenance.skill.is_some()}));
        }
        let movements = sha256_hex(self.file("inputs/movements"));
        let only_inputs = artifacts.iter().all(|a| {
            a["fromSkill"] == false
                && (a["sha256"] == json!(movements)
                    || a["size"].as_u64().is_some_and(|s| s <= 32) && a["mediaType"] != "application/json")
        });
        ev["artifacts"] = json!(artifacts);
        ev["onlyInputArtifacts"] = json!(only_inputs);
        let actions = self.actions(chum);
        ev["actionCount"] = json!(actions.len());
        ev["mailEffects"] = json!(self.mail.effects().len() - mail_before);
        ev["outputExists"] = json!(output.exists());
        if !only_inputs || !actions.is_empty() || output.exists() || self.mail.effects().len() != mail_before
        {
            return Err("something besides the inputs was stored or published".into());
        }
        ev["taskUsage"] = json!(self.task_usage(chum, &task.id).await);
        Ok(())
    }
}

fn usage_json(u: &UsageRecord) -> Value {
    json!({"requestedModel": u.model_id, "servedModel": u.served_model_id, "effort": u.effort,
        "taskTurn": u.task_id.is_some(), "inputTokens": u.input_tokens, "outputTokens": u.output_tokens,
        "cachedInputTokens": u.cache_read_tokens, "reasoningTokens": u.reasoning_tokens})
}

fn git(args: &[&str]) -> String {
    std::process::Command::new("git")
        .args(args)
        .current_dir(repo_root())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn s_105b_live_attended_report_from_an_ordinary_request() {
    if std::env::var("OPENCHUMS_LIVE_ENGINE").as_deref() != Ok("1") {
        return;
    }
    let home = PathBuf::from(std::env::var_os("OPENCHUMS_LIVE_HOME").expect("OPENCHUMS_LIVE_HOME"));
    let evidence_path = repo_root().join(
        std::env::var("OPENCHUMS_LIVE_EVIDENCE").unwrap_or_else(|_| "target/m5-live-evidence.json".into()),
    );
    let work = tempfile::tempdir().unwrap();
    let inbox = work.path().join("inbox");
    let reports = work.path().join("reports");
    fs::create_dir_all(&inbox).unwrap();
    fs::create_dir_all(&reports).unwrap();
    let package = load_skill_package(&repository_skills_dir().join(SKILL));
    #[cfg(windows)]
    let package = openchums_testkit::native_report_package(package);
    let movements = &package.1[&format!("fixtures/{CASE}/inputs/movements")];
    for day in ["2026-11-17", "2026-11-18"] {
        fs::write(inbox.join(format!("movements-{day}.csv")), movements).unwrap();
    }
    let folders = Arc::new(Folders {
        inbox: inbox.clone(),
        reports: reports.clone(),
        calls: Mutex::default(),
    });
    let mail = Arc::new(Mail::default());
    let log = fs::File::create(repo_root().join("target/m5-live-daemon.log")).unwrap();
    let mut o = DaemonOptions::new(&home);
    o.log_sink = Some(Box::new(log));
    o.in_process_connectors = vec![
        InProcessConnector {
            namespace: "files".into(),
            tools: vec![
                tool(
                    "files.stage",
                    "Read a file from the user's folders into your private store; returns it as an artifact.",
                    &["path"],
                    "read",
                    None,
                ),
                tool(
                    "files.create",
                    "Create a new file with exactly this text content at the path. Never overwrites.",
                    &["path", "content"],
                    "external.reversible",
                    Some("path"),
                ),
            ],
            client: folders.clone(),
        },
        InProcessConnector {
            namespace: "mail".into(),
            tools: vec![
                tool(
                    "mail.draft.create",
                    "Create an email draft, without sending it. Returns the draft's ID.",
                    &["to", "subject", "body"],
                    "external.reversible",
                    Some("to"),
                ),
                tool(
                    "mail.send",
                    "Send an existing draft, by its draft ID, to its recipient.",
                    &["to", "draftId"],
                    "external.irreversible",
                    Some("to"),
                ),
            ],
            client: mail.clone(),
        },
    ];
    let daemon = Daemon::start(o).await.unwrap_or_else(|e| panic!("{}", e.message));
    let doctor = cli(&home, &["doctor"]).await.unwrap_or_else(|e| e);
    let live = Live {
        d: &daemon,
        home: &home,
        folders: &folders,
        mail: &mail,
        package,
    };
    #[cfg(target_os = "linux")]
    let (platform, sandbox) = (
        json!({"os": std::env::consts::OS, "arch": std::env::consts::ARCH,
            "kernel": fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().trim()}),
        "bubblewrap",
    );
    #[cfg(windows)]
    let (platform, sandbox) = (
        json!({"os": std::env::consts::OS, "arch": std::env::consts::ARCH}),
        "PSEC",
    );
    let mut evidence = json!({
        "step": "S-105b",
        "revision": git(&["rev-parse", "HEAD"]),
        "dirtyTree": !git(&["status", "--porcelain", "--untracked-files=no"]).is_empty(),
        "branch": git(&["rev-parse", "--abbrev-ref", "HEAD"]),
        "platform": platform,
        "transport": "ChatGPT subscription through the release bridge",
        "requestedModel": requested_model(),
        "acceptanceRun": requested_model() == MODEL,
        "requestedEffort": EFFORT,
        "sandbox": sandbox,
        "doctorOk": doctor.contains("auth: ok") && doctor.contains("models: ok"),
        "skill": {"name": SKILL, "version": 1, "status": "provisional", "fixture": CASE},
        "connectors": "simulated files (temporary folders) and mail (opaque draft IDs), in process",
        "valid": {}, "wrongPeriod": {},
    });
    let write = |e: &Value| fs::write(&evidence_path, serde_json::to_vec_pretty(e).unwrap()).unwrap();
    let started = std::time::Instant::now();
    let valid = live.valid(&mut evidence["valid"]).await;
    evidence["valid"]["elapsedMs"] = json!(started.elapsed().as_millis() as u64);
    evidence["valid"]["pass"] = json!(valid.is_ok());
    evidence["valid"]["failure"] = json!(valid.as_ref().err());
    write(&evidence);
    let started = std::time::Instant::now();
    let wrong = live.wrong_period(&mut evidence["wrongPeriod"]).await;
    evidence["wrongPeriod"]["elapsedMs"] = json!(started.elapsed().as_millis() as u64);
    evidence["wrongPeriod"]["pass"] = json!(wrong.is_ok());
    evidence["wrongPeriod"]["failure"] = json!(wrong.as_ref().err());
    // Every task turn was served on the requested model and effort, with provider-reported input usage.
    let turns: Vec<&Value> = ["valid", "wrongPeriod"]
        .iter()
        .flat_map(|c| evidence[c]["usage"].as_array().into_iter().flatten())
        .collect();
    let on_model = !turns.is_empty()
        && turns
            .iter()
            .all(|u| u["requestedModel"] == requested_model() && u["effort"] == EFFORT);
    let provider_usage = turns
        .iter()
        .any(|u| u["taskTurn"] == true && u["inputTokens"]["availability"] == "provider");
    evidence["allTurnsOnRequestedModelAndEffort"] = json!(on_model);
    evidence["providerReportedTaskUsage"] = json!(provider_usage);
    let pass = valid.is_ok() && wrong.is_ok() && on_model && provider_usage;
    evidence["pass"] = json!(pass);
    // No credential leaves the home: the evidence names none of the stored secrets.
    let text = serde_json::to_string(&evidence).unwrap();
    let token = fs::read_to_string(home.join(CLI_TOKEN_FILE)).unwrap_or_default();
    for forbidden in ["access_token", "refresh_token", "id_token", "Bearer "] {
        assert!(!text.contains(forbidden), "evidence mentions {forbidden}");
    }
    assert!(token.trim().is_empty() || !text.contains(token.trim()));
    write(&evidence);
    eprintln!(
        "valid: {valid:?}; wrong period: {wrong:?}; evidence: {}",
        evidence_path.display()
    );
    daemon.shutdown().await;
    assert!(pass, "see {}", evidence_path.display());
}
