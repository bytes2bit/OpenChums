//! Planning and judging a skill run (§9.1, §14.1, INV-10, INV-12, ADR-0053).
//!
//! A run stages the pinned version's files in the task workspace, runs the declared checks before
//! the script, the script, then the checks after it, each as a sandboxed worker run. Any step that
//! fails stops the run, and the reason is written for the user. Plain logic: the runner in
//! `services` does the staging, running and storing.
use crate::*;
use openchums_protocol::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Where runs live inside a task workspace.
pub const SKILL_RUNS_DIR: &str = "skill-runs";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkillStepKind {
    Check { name: String, phase: SkillCheckPhase },
    Script,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlannedSkillStep {
    pub kind: SkillStepKind,
    /// Arguments with every placeholder resolved to a workspace-relative path.
    pub command: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkillRunPlan {
    pub pin: SkillPin,
    /// The run's folder, relative to the workspace.
    pub run_dir: String,
    /// Where the version's files are staged, relative to the workspace.
    pub skill_dir: String,
    /// Declared input name and the workspace-relative file bound to it, in declared order.
    pub inputs: Vec<(String, String)>,
    /// Declared output name and the workspace-relative file the script writes, in declared order.
    pub outputs: Vec<(String, String)>,
    /// The version's files (relative to `skill_dir`) and their stored hashes.
    pub files: Vec<(String, Sha256)>,
    /// Hash of the version's `scripts/` files, for provenance (§14.1 step 7).
    pub script_hash: Sha256,
    pub steps: Vec<PlannedSkillStep>,
}

fn refuse(message: impl Into<String>) -> ErrorEnvelope {
    ErrorEnvelope::new(ErrorCode::InvalidArgument, message).expect("plain message")
}

/// A path inside the workspace: relative, `/`-separated, without `.`/`..` or empty parts.
pub fn safe_workspace_path(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 512
        && !p.starts_with('/')
        && !p.contains('\\')
        && !p.contains(':')
        && p.split('/')
            .all(|c| !c.is_empty() && c != "." && c != ".." && !c.chars().any(char::is_control))
}

/// An output name usable as a file name on every reference platform.
pub fn safe_output_name(n: &str) -> bool {
    (1..=128).contains(&n.len())
        && n.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The hash of the version's scripts, from the stored file list.
pub fn skill_script_hash(files: &[(String, Sha256)]) -> Sha256 {
    let scripts: Vec<Value> = files
        .iter()
        .filter(|(p, _)| p.starts_with("scripts/"))
        .map(|(p, h)| json!([p, h]))
        .collect();
    hash_canonical(&json!(scripts))
}

/// Whether a task must run its pinned skill before it proposes an external action (S-102i, ADR-0055):
/// it is pinned to a version of its Chum's skill that declares a script, and no run of that skill has
/// succeeded for the task yet. Work without a pin, skills made of instructions only and a pin to a
/// version the Chum does not have (which cannot run, and whose actions no grant covers, so they ask the
/// user) are not held.
pub fn awaits_skill_run(task: &Task, pinned: Option<&SkillVersion>, succeeded: bool) -> bool {
    task.skill_pin.is_some() && !succeeded && pinned.is_some_and(|s| s.meta.run.is_some())
}

/// Plans one run of `skill` with `inputs` bound to workspace files, in the folder named by `run_id`.
pub fn plan_skill_run(
    skill: &SkillVersion,
    files: &[(String, Sha256)],
    inputs: &BTreeMap<String, String>,
    run_id: &str,
) -> Result<SkillRunPlan, ErrorEnvelope> {
    let label = format!("{}@{}", skill.name, skill.version.get());
    let Some(spec) = &skill.meta.run else {
        return Err(refuse(format!("{label} declares no script to run.")));
    };
    for c in &skill.meta.checks {
        if !spec.checks.contains_key(c.name.as_str()) {
            return Err(refuse(format!(
                "{label} declares the check \"{}\" but no command for it.",
                c.name
            )));
        }
    }
    for name in spec.checks.keys() {
        if !skill.meta.checks.iter().any(|c| c.name.as_str() == name) {
            return Err(refuse(format!(
                "{label} has a command for \"{name}\", which is not a declared check."
            )));
        }
    }
    let mut bound = vec![];
    for i in &skill.meta.inputs {
        let Some(path) = inputs.get(i.name.as_str()) else {
            return Err(refuse(format!("The input \"{}\" is missing.", i.name)));
        };
        if !safe_workspace_path(path) {
            return Err(refuse(format!(
                "The input \"{}\" must be a file inside the task workspace.",
                i.name
            )));
        }
        bound.push((i.name.to_string(), path.clone()));
    }
    if let Some(extra) = inputs
        .keys()
        .find(|k| !skill.meta.inputs.iter().any(|i| i.name.as_str() == k.as_str()))
    {
        return Err(refuse(format!("{label} takes no input \"{extra}\".")));
    }
    let run_dir = format!("{SKILL_RUNS_DIR}/{run_id}");
    let skill_dir = format!("{run_dir}/skill");
    let mut outputs = vec![];
    for o in &skill.meta.outputs {
        if !safe_output_name(o.name.as_str()) {
            return Err(refuse(format!(
                "{label} declares the output \"{}\", which is not a usable file name.",
                o.name
            )));
        }
        outputs.push((o.name.to_string(), format!("{run_dir}/out/{}", o.name)));
    }
    let resolve = |args: &[Text<1, 1024>]| -> Result<Vec<String>, ErrorEnvelope> {
        args.iter()
            .map(|a| resolve_placeholders(a.as_str(), &skill_dir, &run_dir, &bound, &outputs))
            .collect()
    };
    let mut steps = vec![];
    for phase in [SkillCheckPhase::Before, SkillCheckPhase::After] {
        if phase == SkillCheckPhase::After {
            steps.push(PlannedSkillStep {
                kind: SkillStepKind::Script,
                command: resolve(&spec.command)?,
            });
        }
        for c in &skill.meta.checks {
            let check = &spec.checks[c.name.as_str()];
            if check.phase == phase {
                steps.push(PlannedSkillStep {
                    kind: SkillStepKind::Check {
                        name: c.name.to_string(),
                        phase,
                    },
                    command: resolve(&check.command)?,
                });
            }
        }
    }
    Ok(SkillRunPlan {
        pin: SkillPin {
            name: skill.name.clone(),
            version: skill.version,
        },
        run_dir,
        skill_dir,
        inputs: bound,
        outputs,
        files: files.to_vec(),
        script_hash: skill_script_hash(files),
        steps,
    })
}

/// Replaces `{skill}`, `{run}`, `{input:NAME}` and `{output:NAME}`; other braces stay as written.
fn resolve_placeholders(
    arg: &str,
    skill_dir: &str,
    run_dir: &str,
    inputs: &[(String, String)],
    outputs: &[(String, String)],
) -> Result<String, ErrorEnvelope> {
    let mut out = String::new();
    let mut rest = arg;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let Some(end) = tail.find('}') else {
            out.push_str(tail);
            return Ok(out);
        };
        let token = &tail[1..end];
        let lookup = |list: &[(String, String)], name: &str, what: &str| {
            list.iter()
                .find(|(n, _)| n == name)
                .map(|(_, p)| p.clone())
                .ok_or_else(|| {
                    refuse(format!(
                        "A command names the {what} \"{name}\", which is not declared."
                    ))
                })
        };
        let value = match token.split_once(':') {
            None if token == "skill" => skill_dir.to_owned(),
            None if token == "run" => run_dir.to_owned(),
            Some(("input", name)) => lookup(inputs, name, "input")?,
            Some(("output", name)) => lookup(outputs, name, "output")?,
            _ => tail[..=end].to_owned(),
        };
        out.push_str(&value);
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The first non-empty line a step printed, kept short.
fn detail(out: &WorkerResult) -> Option<String> {
    [&out.stderr, &out.stdout].into_iter().find_map(|s| {
        s.lines().map(str::trim).find(|l| !l.is_empty()).map(|l| {
            let mut end = l.len().min(300);
            while !l.is_char_boundary(end) {
                end -= 1;
            }
            l[..end].to_owned()
        })
    })
}

/// `None` when the step passed; otherwise why it failed, in plain language.
pub fn skill_step_failure(
    skill: &SkillVersion,
    step: &PlannedSkillStep,
    out: &WorkerResult,
) -> Option<String> {
    if !out.timed_out && out.exit_code == Some(0) {
        return None;
    }
    let what = match &step.kind {
        SkillStepKind::Check { name, .. } => {
            let description = skill
                .meta
                .checks
                .iter()
                .find(|c| c.name.as_str() == name)
                .map(|c| c.description.trim())
                .filter(|d| !d.is_empty());
            match description {
                Some(d) => format!("The check \"{name}\" ({d})"),
                None => format!("The check \"{name}\""),
            }
        }
        SkillStepKind::Script => format!("The script of {}@{}", skill.name, skill.version.get()),
    };
    Some(if out.timed_out {
        format!("{what} did not finish in time.")
    } else {
        match (detail(out), out.exit_code) {
            (Some(d), _) => format!("{what} failed: {d}"),
            (None, Some(code)) => format!("{what} failed with exit code {code}."),
            (None, None) => format!("{what} was stopped before it finished."),
        }
    })
}

/// A media type for an output file, from its extension.
pub fn output_media_type(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("csv") => "text/csv",
        Some("txt") | Some("log") => "text/plain",
        Some("md") => "text/markdown",
        Some("json") => "application/json",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("xls") => "application/vnd.ms-excel",
        Some("pdf") => "application/pdf",
        Some("html") => "text/html",
        _ => "application/octet-stream",
    }
}

/// What a run's outputs record about where they came from (§14.1 step 7).
pub fn skill_run_provenance(
    plan: &SkillRunPlan,
    input_hashes: &[Sha256],
    task: Option<&TaskId>,
    tainted: bool,
) -> ArtifactProvenance {
    ArtifactProvenance {
        inputs: input_hashes.to_vec(),
        skill: Some(plan.pin.clone()),
        script_hash: Some(plan.script_hash.clone()),
        task_id: task.cloned(),
        tainted,
    }
}

/// A run the model asks for: each declared input bound to a workspace-relative file or to one of the
/// Chum's artifacts, which the runner writes into the run's folder first (ADR-0055).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkillRunRequest {
    pub inputs: BTreeMap<String, String>,
    pub artifacts: BTreeMap<String, Sha256>,
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq)]
pub enum SkillRunOutcome {
    /// Every step passed. The outputs are stored artifacts, by declared name.
    Succeeded {
        run_dir: String,
        outputs: Vec<(String, Sha256)>,
        checks: Vec<String>,
    },
    /// A step failed and the task was stopped with this reason.
    Failed { reason: String },
    /// Nothing ran, or the run was stopped before a step started: the plan or the policy refused.
    Refused { reason: String },
}

/// The run mode of a session (§9.2): a conversation, or a task the user asked for, is attended; a
/// task from a trigger is not. Learning sessions do not yet record their skill, so they run as
/// attended sessions and a draft runs nowhere (ADR-0052).
pub fn session_run_mode(kind: SessionKind, task: Option<&Task>) -> RunMode {
    match (kind, task) {
        (SessionKind::Task | SessionKind::Maintenance, Some(t)) if t.trigger_id.is_some() => {
            RunMode::Unattended
        }
        (SessionKind::Maintenance, _) => RunMode::Unattended,
        _ => RunMode::Attended,
    }
}

/// Where a version keeps its fixture cases (§9.1): `fixtures/<case>/inputs/<input>`,
/// `fixtures/<case>/expected/<output>` and `fixtures/<case>/fixture.json`.
pub const FIXTURES_DIR: &str = "fixtures";
/// The file naming a case's source run.
pub const FIXTURE_CASE_FILE: &str = "fixture.json";
/// The audit verb of one fixture case checked against a version (ADR-0054).
pub const FIXTURE_AUDIT_VERB: &str = "skill.fixture_checked";

/// What `fixture.json` says about a case: the real run it was taken from (D-14).
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FixtureCaseInfo {
    pub source: Text<1, 200>,
    #[serde(default)]
    pub description: Option<Text<0, 1000>>,
}

/// One fixture case of a version: its declared inputs and expected outputs, as version-relative paths.
#[derive(Clone, Debug, PartialEq)]
pub struct FixtureCase {
    pub name: String,
    /// Declared input name and the version file holding it, in declared order.
    pub inputs: Vec<(String, String)>,
    /// Declared output name and the version file it must equal, in declared order.
    pub expected: Vec<(String, String)>,
}

/// The version's fixture cases, sorted by name. Every case holds each declared input and expected
/// output and its `fixture.json`, and nothing else.
pub fn fixture_cases(
    skill: &SkillVersion,
    files: &[(String, Sha256)],
) -> Result<Vec<FixtureCase>, ErrorEnvelope> {
    let label = format!("{}@{}", skill.name, skill.version.get());
    let mut by_case: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (path, _) in files {
        if let Some(rest) = path.strip_prefix(&format!("{FIXTURES_DIR}/"))
            && let Some((case, file)) = rest.split_once('/')
        {
            by_case.entry(case).or_default().push(file);
        }
    }
    if by_case.is_empty() {
        return Err(refuse(format!("{label} has no fixture cases.")));
    }
    let mut cases = vec![];
    for (case, present) in by_case {
        let wanted: Vec<(String, String)> = skill
            .meta
            .inputs
            .iter()
            .map(|i| (i.name.to_string(), format!("inputs/{}", i.name)))
            .collect();
        let expected: Vec<(String, String)> = skill
            .meta
            .outputs
            .iter()
            .map(|o| (o.name.to_string(), format!("expected/{}", o.name)))
            .collect();
        for (name, file) in wanted.iter().chain(&expected) {
            if !present.contains(&file.as_str()) {
                return Err(refuse(format!(
                    "The fixture case \"{case}\" of {label} has no file for \"{name}\" ({file})."
                )));
            }
        }
        if !present.contains(&FIXTURE_CASE_FILE) {
            return Err(refuse(format!(
                "The fixture case \"{case}\" of {label} has no {FIXTURE_CASE_FILE}."
            )));
        }
        if let Some(extra) = present
            .iter()
            .find(|f| **f != FIXTURE_CASE_FILE && !wanted.iter().chain(&expected).any(|(_, w)| w == *f))
        {
            return Err(refuse(format!(
                "The fixture case \"{case}\" of {label} holds {extra}, which no declared input or output names."
            )));
        }
        let at = |list: Vec<(String, String)>| {
            list.into_iter()
                .map(|(n, f)| (n, format!("{FIXTURES_DIR}/{case}/{f}")))
                .collect()
        };
        cases.push(FixtureCase {
            name: case.to_owned(),
            inputs: at(wanted),
            expected: at(expected),
        });
    }
    Ok(cases)
}

/// Reads a case's `fixture.json`.
pub fn parse_fixture_case_info(case: &str, bytes: &[u8]) -> Result<FixtureCaseInfo, ErrorEnvelope> {
    // serde_json rejects invalid UTF-8 and unpaired surrogate escapes (D-37, ADR-0014).
    serde_json::from_slice::<FixtureCaseInfo>(bytes)
        .ok()
        .ok_or_else(|| {
            refuse(format!(
                "The {FIXTURE_CASE_FILE} of the fixture case \"{case}\" must be {{\"source\": \"…\"}} with an optional description."
            ))
        })
}

/// Where a fixture input is placed for a run, relative to the workspace.
pub fn run_input_path(run_dir: &str, input: &str) -> Option<String> {
    safe_output_name(input).then(|| format!("{run_dir}/in/{input}"))
}

/// How one fixture case ended: each declared check's status and the comparison with the expected files.
#[derive(Clone, Debug, PartialEq)]
pub struct FixtureCaseOutcome {
    pub case: String,
    pub source: String,
    /// Each declared check, in declared order: `pass`, `fail` or `not_run`.
    pub checks: Vec<(String, String)>,
    /// `None` when the script did not complete, so nothing was compared.
    pub expected_matched: Option<bool>,
    /// Why the case did not pass, in plain language.
    pub reason: Option<String>,
}

impl FixtureCaseOutcome {
    pub fn passed(&self) -> bool {
        self.expected_matched == Some(true) && self.checks.iter().all(|(_, s)| s == "pass")
    }
}

fn audit_text(value: &str) -> Text<0, 512> {
    let mut end = value.len().min(512);
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    Text::new(&value[..end]).expect("bounded text")
}

/// The refs of a `skill.fixture_checked` entry: the version (by content hash too), the case, its source,
/// each check's status and the comparison. Audit entries hold no content (§5).
pub fn fixture_audit_refs(
    skill: &SkillVersion,
    outcome: &FixtureCaseOutcome,
    run_dir: &str,
) -> BTreeMap<String, Text<0, 512>> {
    let mut refs = BTreeMap::new();
    refs.insert("chum".to_owned(), audit_text(skill.chum_id.as_str()));
    refs.insert(
        "skill".to_owned(),
        audit_text(&format!("{}@{}", skill.name, skill.version.get())),
    );
    refs.insert("contentHash".to_owned(), audit_text(skill.content_hash.as_str()));
    refs.insert("case".to_owned(), audit_text(&outcome.case));
    refs.insert("source".to_owned(), audit_text(&outcome.source));
    refs.insert("run".to_owned(), audit_text(run_dir));
    refs.insert(
        "expected".to_owned(),
        audit_text(match outcome.expected_matched {
            Some(true) => "match",
            Some(false) => "differ",
            None => "not_run",
        }),
    );
    for (name, status) in &outcome.checks {
        refs.insert(format!("check:{name}"), audit_text(status));
    }
    if let Some(r) = &outcome.reason {
        refs.insert("reason".to_owned(), audit_text(r));
    }
    refs
}

/// The fixture results recorded for exactly this version (same Chum, name, version and content hash),
/// the latest per case, from `skill.fixture_checked` entries in the order they were written.
pub fn recorded_fixture_results(entries: &[AuditEntry], skill: &SkillVersion) -> Vec<FixtureResult> {
    let label = format!("{}@{}", skill.name, skill.version.get());
    let mut latest: BTreeMap<String, FixtureResult> = BTreeMap::new();
    for e in entries.iter().filter(|e| e.what.as_str() == FIXTURE_AUDIT_VERB) {
        let r = |k: &str| e.refs.get(k).map(|t| t.as_str());
        if r("chum") != Some(skill.chum_id.as_str())
            || r("skill") != Some(label.as_str())
            || r("contentHash") != Some(skill.content_hash.as_str())
        {
            continue;
        }
        let (Some(case), Some(source)) = (r("case"), r("source")) else {
            continue;
        };
        let checks = e
            .refs
            .iter()
            .filter_map(|(k, v)| k.strip_prefix("check:").map(|n| (n.to_owned(), v.to_string())))
            .collect();
        latest.insert(
            case.to_owned(),
            FixtureResult {
                case_id: case.to_owned(),
                source_run_id: source.to_owned(),
                checks,
                expected_matched: r("expected") == Some("match"),
            },
        );
    }
    latest.into_values().collect()
}

#[cfg(test)]
#[path = "skill_run_tests.rs"]
mod tests;
