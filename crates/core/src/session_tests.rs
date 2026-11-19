use super::*;
use crate::DEFAULT_CONTEXT_BUDGETS;
use serde_json::{Value, json};

fn at(n: i64) -> EpochMs {
    EpochMs::new(n).unwrap()
}
fn chum() -> Chum {
    serde_json::from_value(
        json!({"id":"chum_000001","name":"Ledger","timezone":"Europe/Paris",
        "locale":"fr-FR","paused":false,"createdAt":0}),
    )
    .unwrap()
}
fn task(input: Value) -> Task {
    serde_json::from_value(
        json!({"id":"task_000001","chumId":"chum_000001","idempotencyKey":"k1",
        "title":"Reconcile March statements","state":"running","leases":[],"budget":{},"routePolicy":{},
        "input":input,"createdAt":0,"updatedAt":0}),
    )
    .unwrap()
}
fn sid(n: u32) -> SessionId {
    SessionId::new(format!("ses_{n:06}")).unwrap()
}
fn session(state: SessionState) -> Session {
    let mut s = plan_session(sid(1), &chum().id, SessionKind::Conversation, None, None, at(5));
    s.state = state;
    s
}

#[test]
fn only_the_listed_session_moves_are_allowed_and_closing_is_stamped() {
    let all = [Active, Parked, Closed, Archived];
    for from in all {
        for to in all {
            let ok = transition_session(&session(from), to, at(9)).is_ok();
            assert_eq!(
                ok,
                SESSION_TRANSITIONS.contains(&(from, to)),
                "{from:?} -> {to:?}"
            );
        }
    }
    let closed = transition_session(&session(Active), Closed, at(9)).unwrap();
    assert_eq!(closed.closed_at, Some(at(9)));
    assert_eq!(
        transition_session(&session(Active), Parked, at(9))
            .unwrap()
            .closed_at,
        None
    );
}

#[test]
fn a_session_starts_tainted_for_untrusted_input_and_inherits_taint_on_rotation() {
    let clean = task(json!({"triggerId":"trg_000001","fireAt":1}));
    let untrusted = task(json!({"triggerId":"trg_000001","untrusted":true,"events":[]}));
    let c = chum();
    let s = plan_session(sid(1), &c.id, SessionKind::Task, Some(&clean), None, at(1));
    assert!(!s.tainted);
    assert_eq!((s.state, s.task_id.clone()), (Active, Some(clean.id.clone())));
    assert!(plan_session(sid(2), &c.id, SessionKind::Task, Some(&untrusted), None, at(1)).tainted);
    let mut prev = s.clone();
    prev.tainted = true;
    let next = plan_session(sid(3), &c.id, SessionKind::Task, Some(&clean), Some(&prev), at(2));
    assert!(next.tainted);
    assert_eq!(next.previous_session_id, Some(prev.id));
}

#[test]
fn a_session_rotates_at_its_turn_or_token_limit_only_while_active() {
    let limits = ContinuationLimits {
        max_turns: 3,
        max_tokens: 1000,
    };
    let mut s = session(Active);
    s.turns = NonNegInt::new(2).unwrap();
    assert!(!needs_rotation(&s, 999, limits));
    assert!(needs_rotation(&s, 1000, limits));
    s.turns = NonNegInt::new(3).unwrap();
    assert!(needs_rotation(&s, 0, limits));
    s.state = Parked;
    assert!(!needs_rotation(&s, 5000, limits));
}

#[test]
fn a_handoff_note_is_read_from_the_reply_and_bounded() {
    let reply = "Here it is:\n{\"goal\":\"Reconcile March\",\"state\":\"3 of 5 statements matched\",\
        \"decisions\":[\"Use the bank's CSV\",\" \"],\"openQuestions\":[\"Is the 12 March fee expected?\"]}\nDone.";
    let note = parse_handoff_note(reply).unwrap();
    assert_eq!(note.goal, "Reconcile March");
    assert_eq!(note.state, "3 of 5 statements matched");
    assert_eq!(note.decisions, ["Use the bank's CSV"]);
    assert_eq!(note.open_questions, ["Is the 12 March fee expected?"]);
    assert_eq!(parse_handoff_note("I have nothing to add."), None);
    assert_eq!(parse_handoff_note("{\"goal\":\"\",\"state\":\" \"}"), None);
    assert_eq!(parse_handoff_note("{not json}"), None);
    let long = json!({"goal":"g","state":"x".repeat(9000),"decisions":vec!["d"; 50]}).to_string();
    let note = parse_handoff_note(&long).unwrap();
    assert_eq!(note.state.chars().count(), 4000);
    assert_eq!(note.decisions.len(), 20);
}

#[test]
fn the_runtime_writes_a_note_from_the_task_when_the_session_gives_none() {
    let t = task(json!({}));
    let note = fallback_handoff_note(Some(&t));
    assert_eq!(note.goal, "Reconcile March statements");
    assert!(note.state.contains("running"), "{}", note.state);
    assert!(
        fallback_handoff_note(None)
            .state
            .contains("without a handoff note")
    );
}

#[test]
fn the_start_up_packet_carries_identity_task_and_handoff() {
    let c = chum();
    let t = task(json!({}));
    let s = plan_session(sid(2), &c.id, SessionKind::Task, Some(&t), None, at(1));
    let note = HandoffNote {
        goal: "Reconcile March".into(),
        state: "3 of 5 statements matched".into(),
        decisions: vec!["Use the bank's CSV".into()],
        open_questions: vec![],
    };
    let packet = session_context_packet(
        &SessionContext {
            session: &s,
            chum: &c,
            responsibilities: &[],
            task: Some(&t),
            handoff: Some(&note),
            tools: &[],
            skills: &[],
            memories: &[],
            dialogue: &[],
            pinned_skill_text: None,
            now: at(1_794_895_200_000),
        },
        DEFAULT_CONTEXT_BUDGETS,
    );
    assert!(packet.prefix.contains(SESSION_INSTRUCTIONS));
    assert!(packet.prefix.contains("Ledger"), "{}", packet.prefix);
    assert!(packet.suffix.contains("Reconcile March statements"));
    assert!(packet.suffix.contains("3 of 5 statements matched"));
    assert!(packet.suffix.contains("Use the bank's CSV"));
    assert!(
        packet.suffix.contains("2026-11-17T07:00:00+01:00"),
        "{}",
        packet.suffix
    );
    // A conversation rotated without a task still carries the note.
    let conv = plan_session(sid(3), &c.id, SessionKind::Conversation, None, None, at(1));
    let packet = session_context_packet(
        &SessionContext {
            session: &conv,
            chum: &c,
            responsibilities: &[],
            task: None,
            handoff: Some(&note),
            tools: &[],
            skills: &[],
            memories: &[],
            dialogue: &[],
            pinned_skill_text: None,
            now: at(1),
        },
        DEFAULT_CONTEXT_BUDGETS,
    );
    assert!(packet.suffix.contains("3 of 5 statements matched"));
}

fn tool(name: &str, effect: Option<&str>) -> ToolDescriptor {
    let mut v = json!({"name":name,"description":format!("The {name} tool"),
        "inputSchema":{"type":"object","properties":{"path":{"type":"string"}}}});
    if let Some(e) = effect {
        v["effect"] = json!(e);
    }
    serde_json::from_value(v).unwrap()
}
fn tools() -> Vec<ToolDescriptor> {
    vec![
        tool("files.read", Some("read")),
        tool("chum.memory.propose", Some("internal")),
        tool("files.overwrite", Some("external.irreversible")),
        tool("mail.send", None),
    ]
}
fn skill(name: &str, version: u64, status: &str) -> SkillVersion {
    serde_json::from_value(json!({"chumId":"chum_000001","name":name,"version":version,
        "contentHash":"b".repeat(64),"status":status,"meta":{"description":format!("{name} v{version}"),
        "inputs":[],"outputs":[],"checks":[],"neededTools":[],"statusHistory":[],"provenance":[]},
        "createdAt":0}))
    .unwrap()
}
fn memory(id: u32, statement: &str, label: &str) -> MemoryRecord {
    serde_json::from_value(
        json!({"id":format!("mem_{id:06}"),"chumId":"chum_000001","kind":"fact",
        "subjectKey":format!("report.fact{id}"),"statement":statement,"epistemic":label,
        "provenance":[{"kind":"session","ref":"ses_000009"}],"scope":"chum","createdAt":0}),
    )
    .unwrap()
}
fn message(seq: u64, role: &str, text: &str) -> Message {
    serde_json::from_value(
        json!({"id":format!("msg_{seq:06}"),"chumId":"chum_000001","seq":seq,
        "sessionId":"ses_000001","role":role,"content":{"text":text},"createdAt":0}),
    )
    .unwrap()
}

struct Parts {
    task: Task,
    note: HandoffNote,
    tools: Vec<ToolDescriptor>,
    skills: Vec<SkillVersion>,
    memories: Vec<MemoryRecord>,
    dialogue: Vec<Message>,
    now: EpochMs,
}
fn parts() -> Parts {
    Parts {
        task: task(json!({})),
        note: HandoffNote {
            goal: "Reconcile March".into(),
            state: "3 of 5 statements matched".into(),
            decisions: vec![],
            open_questions: vec![],
        },
        tools: tools(),
        skills: vec![
            skill("bank-reconcile", 1, "verified"),
            skill("bank-reconcile", 2, "provisional"),
            skill("old-report", 1, "retired"),
            skill("drafty", 1, "draft"),
        ],
        memories: vec![memory(1, "Statements arrive on the 3rd.", "observed")],
        dialogue: vec![
            message(1, "user", "Which bank is it?"),
            message(2, "chum", "The cooperative bank."),
        ],
        now: at(1_794_895_200_000),
    }
}
fn packet_of(p: &Parts, kind: SessionKind) -> ContextPacket {
    let c = chum();
    let s = plan_session(
        sid(1),
        &c.id,
        kind,
        (kind == SessionKind::Task).then_some(&p.task),
        None,
        at(1),
    );
    session_context_packet(
        &SessionContext {
            session: &s,
            chum: &c,
            responsibilities: &[],
            task: (kind == SessionKind::Task).then_some(&p.task),
            handoff: Some(&p.note),
            tools: &p.tools,
            skills: &p.skills,
            memories: &p.memories,
            dialogue: &p.dialogue,
            pinned_skill_text: None,
            now: p.now,
        },
        DEFAULT_CONTEXT_BUDGETS,
    )
}

/// The serialized prefix for fixed inputs. A change here changes every Chum's prefix version and cold-starts
/// its provider cache (§7.6), so it must be deliberate: update the snapshot and the serialization version.
const PREFIX_SNAPSHOT: &str = include_str!("snapshots/session_prefix.txt");

#[test]
fn inv_17_the_session_prefix_matches_its_serialization_snapshot() {
    let packet = packet_of(&parts(), SessionKind::Task);
    assert_eq!(packet.prefix, PREFIX_SNAPSHOT.trim_end_matches('\n'));
    assert_eq!(packet.fingerprint.prefix_hash, crate::sha256_hex(&packet.prefix));
}

#[test]
fn inv_17_a_changing_task_suffix_never_rewrites_the_pinned_prefix() {
    let base = parts();
    let first = packet_of(&base, SessionKind::Task);
    let mut changed = parts();
    changed.task.state = TaskState::WaitingInput;
    changed.task.title = Title::new("Reconcile April statements").unwrap();
    changed.note.state = "5 of 5 statements matched".into();
    changed.memories = vec![memory(2, "The fee is expected.", "user_stated")];
    changed.dialogue.push(message(3, "user", "Thanks."));
    changed.dialogue.push(message(4, "chum", "You're welcome."));
    changed.now = at(1_794_981_600_000);
    let second = packet_of(&changed, SessionKind::Task);
    assert_ne!(second.suffix, first.suffix);
    assert_eq!(second.prefix, first.prefix);
    assert_eq!(second.fingerprint, first.fingerprint);
    for moving in [
        "Reconcile",
        "statements matched",
        "Statements arrive",
        "cooperative bank",
        "2026-11-",
    ] {
        assert!(!first.prefix.contains(moving), "{moving} leaked into the prefix");
        assert!(
            first.suffix.contains(moving),
            "{moving} is missing from the suffix"
        );
    }
    let id = PrefixVersionId::new("pfx_000001").unwrap();
    assert_eq!(
        prefix_version_of(&first, id.clone(), &chum().id, at(1)),
        prefix_version_of(&second, id, &chum().id, at(1))
    );
}

#[test]
fn inv_17_tools_skills_and_instructions_make_a_new_prefix_version() {
    let id = || PrefixVersionId::new("pfx_000001").unwrap();
    let version = |p: &Parts| prefix_version_of(&packet_of(p, SessionKind::Task), id(), &chum().id, at(1));
    let base = version(&parts());
    let mut p = parts();
    p.tools.pop();
    let fewer = version(&p);
    assert_ne!(fewer.tool_schema_hash, base.tool_schema_hash);
    let mut p = parts();
    p.tools[0].description = "Reads a granted file by range".into();
    assert_ne!(version(&p).tool_schema_hash, base.tool_schema_hash);
    let mut p = parts();
    p.skills.push(skill("bank-reconcile", 3, "verified"));
    assert_ne!(version(&p).profile_hash, base.profile_hash);
    assert_eq!(version(&p).tool_schema_hash, base.tool_schema_hash);
    let mut p = parts();
    p.task.skill_pin = Some(serde_json::from_value(json!({"name":"bank-reconcile","version":1})).unwrap());
    assert_ne!(version(&p).skill_pins, base.skill_pins);
    assert_eq!(
        base.instructions_hash,
        crate::sha256_hex(format!(
            "# Runtime instructions v{SESSION_INSTRUCTIONS_VERSION}\n{SESSION_INSTRUCTIONS}"
        ))
    );
}

#[test]
fn the_packet_carries_policy_skills_memories_and_the_dialogue_so_far() {
    let p = parts();
    let packet = packet_of(&p, SessionKind::Conversation);
    assert!(
        packet
            .prefix
            .contains("Without asking: chum.memory.propose, files.read."),
        "{}",
        packet.prefix
    );
    assert!(
        packet
            .prefix
            .contains("Needs the user's approval or a standing grant: files.overwrite, mail.send.")
    );
    assert!(
        packet
            .prefix
            .contains("bank-reconcile@2 [provisional]: bank-reconcile v2")
    );
    assert!(!packet.prefix.contains("bank-reconcile@1"));
    assert!(!packet.prefix.contains("old-report") && !packet.prefix.contains("drafty"));
    assert!(
        packet
            .prefix
            .contains("chum.memory.propose, files.overwrite, files.read, mail.send")
    );
    assert!(
        packet
            .suffix
            .contains("[observed] Statements arrive on the 3rd. — session ses_000009")
    );
    let dialogue = packet.suffix.find("User: Which bank is it?").unwrap();
    assert!(dialogue < packet.suffix.find("You: The cooperative bank.").unwrap());
}

#[test]
fn adr_0047_the_lineage_dialogue_leaves_out_messages_the_next_turn_delivers() {
    let answered = [message(1, "user", "a"), message(2, "chum", "b")];
    assert_eq!(session_lineage_dialogue(&answered).len(), 2);
    let mut waiting = answered.to_vec();
    waiting.push(message(4, "user", "d"));
    waiting.insert(0, message(3, "user", "c"));
    let seen: Vec<_> = session_lineage_dialogue(&waiting)
        .into_iter()
        .map(|d| d.seq)
        .collect();
    assert_eq!(seen, [1, 2]);
    assert!(session_lineage_dialogue(&[message(1, "user", "only")]).is_empty());
}
