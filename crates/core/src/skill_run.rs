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

/// A run the model asks for: each declared input bound to a workspace-relative file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkillRunRequest {
    pub inputs: BTreeMap<String, String>,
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

#[cfg(test)]
#[path = "skill_run_tests.rs"]
mod tests;
