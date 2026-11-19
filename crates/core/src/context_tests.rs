use super::*;
use crate::domain_test_helpers::*;
use serde_json::json;
fn base() -> ContextInputs {
    ContextInputs {
        session_kind: SessionKind::Task,
        instructions: ContextInstructions {
            version: "1".into(),
            text: "Act only through your tools. Label forecasts as expectations.".into(),
        },
        tool_schemas: vec![
            decode(
                json!({"name":"files.read","description":"Read a granted file","inputSchema":{"type":"object","properties":{"path":{"type":"string"}}}}),
            ),
            decode(
                json!({"name":"chum.memory.search","description":"Search memory","inputSchema":{"type":"object"}}),
            ),
        ],
        tools_listed_separately: false,
        identity: ContextIdentity {
            chum_name: "Ledger".into(),
            profile: "Helps with the warehouse quantity report.".into(),
            preferences: vec!["Reply in French".into()],
            responsibilities: vec![ContextResponsibility {
                title: "Daily report".into(),
                description: "Prepare the quantity report each weekday.".into(),
            }],
        },
        policy: ContextPolicy {
            allowed: vec!["files.read".into(), "chum.memory.search".into()],
            requires_approval: vec!["files.write".into(), "mail.send".into()],
        },
        skills: vec![ContextSkill {
            name: "quantity-report".into(),
            version: 2,
            status: SkillStatus::Verified,
            description: "Daily quantity report".into(),
        }],
        skill_pins: decode(json!([{"name":"quantity-report","version":2}])),
        task: Some(ContextTask {
            objective: "Prepare today's quantity report".into(),
            state: "running".into(),
            scope: None,
            user_words: vec![],
            blockers: vec![],
            budget: None,
            handoff: None,
            inputs: vec![ContextArtifactRef {
                name: "stock.xlsx".into(),
                sha256: Sha256::new("a".repeat(64)).unwrap(),
                media_type: "application/vnd.ms-excel".into(),
                size: 52000000,
            }],
        }),
        pinned_skill: None,
        now: "2026-11-17 07:30 Europe/Paris".into(),
        memories: vec![ContextMemory {
            id: "mem_000001".into(),
            statement: "Inputs arrive in ~/Inbox/Reports.".into(),
            epistemic: EpistemicLabel::UserStated,
            source: "conversation 2026-11-02".into(),
        }],
        dialogue: vec![],
    }
}
fn huge(n: usize) -> String {
    "lorem ipsum dolor sit amet ".repeat(n)
}
fn assemble(i: &ContextInputs) -> ContextPacket {
    assemble_context(i, DEFAULT_CONTEXT_BUDGETS, &APPROX_TOKEN_ESTIMATOR)
}
#[test]
fn inv_06_all_large_sections_stay_within_budgets() {
    let mut i = base();
    i.session_kind = SessionKind::Conversation;
    i.identity.profile = huge(10000);
    i.identity.preferences = (0..500).map(|n| format!("pref {n}")).collect();
    i.identity.responsibilities.clear();
    i.skills = (0..2000)
        .map(|n| ContextSkill {
            name: format!("skill-{n}"),
            version: 1,
            status: SkillStatus::Verified,
            description: huge(5),
        })
        .collect();
    i.task.as_mut().unwrap().objective = huge(5000);
    i.task.as_mut().unwrap().inputs.clear();
    i.memories = (0..10000)
        .map(|n| ContextMemory {
            id: format!("m{n}"),
            statement: huge(3),
            epistemic: EpistemicLabel::Observed,
            source: "s".into(),
        })
        .collect();
    i.dialogue = (0..5000)
        .map(|n| ContextDialogue {
            seq: n + 1,
            role: if n % 2 == 0 {
                MessageRole::User
            } else {
                MessageRole::Chum
            },
            text: huge(4),
        })
        .collect();
    let p = assemble(&i);
    for s in &p.sections {
        assert!(s.tokens <= DEFAULT_CONTEXT_BUDGETS.section(s.name));
    }
    assert!(p.assembled_tokens <= DEFAULT_CONTEXT_BUDGETS.total);
    assert!(
        p.sections
            .iter()
            .all(|s| s.name == SectionName::Policy || s.truncated)
    );
}
#[test]
fn inv_06_packet_size_independent_of_history_length() {
    let mut small = base();
    small.memories = (0..200)
        .map(|n| ContextMemory {
            id: format!("m{n}"),
            statement: format!("fact {n} {}", huge(2)),
            epistemic: EpistemicLabel::Observed,
            source: "s".into(),
        })
        .collect();
    let mut big = small.clone();
    big.memories = (0..10000)
        .map(|n| ContextMemory {
            id: format!("m{n}"),
            statement: format!("fact {n} {}", huge(2)),
            epistemic: EpistemicLabel::Observed,
            source: "s".into(),
        })
        .collect();
    assert_eq!(assemble(&big).assembled_tokens, assemble(&small).assembled_tokens);
}
#[test]
fn recent_dialogue_is_chronological_bounded_and_rendered_for_any_kind() {
    // Which messages a session sees is the caller's choice (ADR-0047); assembly keeps the newest that fit,
    // oldest first, for every session kind.
    for kind in [
        SessionKind::Conversation,
        SessionKind::Task,
        SessionKind::Maintenance,
    ] {
        let mut i = base();
        i.session_kind = kind;
        i.dialogue = (0..2000)
            .map(|n| ContextDialogue {
                seq: n + 1,
                role: MessageRole::User,
                text: format!("message {} {}", n + 1, huge(3)),
            })
            .collect();
        let p = assemble(&i);
        let section = p
            .sections
            .iter()
            .find(|s| s.name == SectionName::RecentDialogue)
            .unwrap();
        let text = &section.text;
        assert!(text.contains("message 2000 "), "{kind:?}");
        assert!(!text.contains("message 1 "), "{kind:?}");
        assert!(text.find("message 1999 ").unwrap() < text.find("message 2000 ").unwrap());
        assert!(section.truncated);
        assert!(section.tokens <= DEFAULT_CONTEXT_BUDGETS.recent_dialogue);
        assert!(p.suffix.contains("message 2000 ") && !p.prefix.contains("message 2000 "));
        i.dialogue.clear();
        let empty = assemble(&i);
        let section = empty
            .sections
            .iter()
            .find(|s| s.name == SectionName::RecentDialogue)
            .unwrap();
        assert_eq!(section.text, "");
    }
}
#[test]
fn inv_17_tools_listed_separately_are_named_but_hashed_in_full() {
    let full = assemble(&base());
    let mut i = base();
    i.tools_listed_separately = true;
    let named = assemble(&i);
    assert!(
        named
            .prefix
            .contains("Your tools come with each request: chum.memory.search, files.read."),
        "{}",
        named.prefix
    );
    assert!(!named.prefix.contains("Read a granted file"));
    assert!(full.prefix.contains("Read a granted file"));
    assert_eq!(
        named.fingerprint.tool_schema_hash,
        full.fingerprint.tool_schema_hash
    );
    // A changed schema behind an unchanged name still changes the recorded version.
    i.tool_schemas[0].description = "Read a granted file, now with ranges".into();
    let changed = assemble(&i);
    assert_eq!(changed.prefix, named.prefix);
    assert_ne!(
        changed.fingerprint.tool_schema_hash,
        named.fingerprint.tool_schema_hash
    );
}
#[test]
fn large_inputs_are_referenced() {
    let p = assemble(&base());
    assert!(p.suffix.contains(&format!("sha256 {}", "a".repeat(64))));
    assert!(p.suffix.contains("52000000 bytes"));
}
#[test]
fn inv_17_prefix_order_is_deterministic() {
    let a = assemble(&base());
    let mut i = base();
    i.tool_schemas.reverse();
    i.identity.responsibilities.reverse();
    let b = assemble(&i);
    assert_eq!(b.prefix, a.prefix);
    assert_eq!(b.fingerprint, a.fingerprint);
}
#[test]
fn inv_17_suffix_changes_preserve_prefix() {
    let a = assemble(&base());
    let mut i = base();
    i.now = "2026-11-18 07:30 Europe/Paris".into();
    let t = i.task.as_mut().unwrap();
    t.objective = "Tomorrow's report".into();
    t.state = "ready".into();
    t.inputs.clear();
    i.memories = vec![ContextMemory {
        id: "mem_000009".into(),
        statement: "New fact".into(),
        epistemic: EpistemicLabel::Observed,
        source: "x".into(),
    }];
    let b = assemble(&i);
    assert_eq!(b.prefix, a.prefix);
    assert_eq!(b.fingerprint.prefix_hash, a.fingerprint.prefix_hash);
    assert_ne!(b.suffix, a.suffix);
    assert!(!a.prefix.contains("2026-11-17"));
}
#[test]
fn inv_17_tool_and_instruction_changes_fingerprint() {
    let a = assemble(&base());
    let mut i = base();
    i.tool_schemas.push(decode(
        json!({"name":"files.write","description":"w","inputSchema":{}}),
    ));
    let t = assemble(&i);
    assert_ne!(t.fingerprint.tool_schema_hash, a.fingerprint.tool_schema_hash);
    assert_ne!(t.fingerprint.prefix_hash, a.fingerprint.prefix_hash);
    let mut i = base();
    i.instructions.version = "2".into();
    assert_ne!(
        assemble(&i).fingerprint.instructions_hash,
        a.fingerprint.instructions_hash
    );
}
#[test]
fn estimator_is_pluggable() {
    let words = |s: &str| s.split_whitespace().count();
    let p = assemble_context(&base(), DEFAULT_CONTEXT_BUDGETS, &words);
    assert!(p.assembled_tokens < assemble(&base()).assembled_tokens);
}
#[test]
fn unicode_budget_uses_utf16_and_valid_truncation() {
    assert_eq!(APPROX_TOKEN_ESTIMATOR.estimate("😀😀"), 2);
    let mut i = base();
    i.identity.profile = "😀".repeat(5000);
    let p = assemble(&i);
    assert!(p.sections[0].truncated);
    assert!(p.sections[0].tokens <= 800);
    assert!(
        serde_json::from_str::<serde_json::Value>(&serde_json::to_string(&p.sections[0].text).unwrap())
            .is_ok()
    );
}
#[test]
fn small_total_shrinks_changing_sections_and_handoff_is_carried() {
    let mut i = base();
    let t = i.task.as_mut().unwrap();
    t.handoff = Some(HandoffNote {
        goal: "make report".into(),
        state: "in progress".into(),
        decisions: vec!["use stock".into()],
        open_questions: vec!["where?".into()],
    });
    t.scope = Some("Reports".into());
    t.budget = Some("50 tokens".into());
    t.blockers = vec!["missing file".into()];
    let p = assemble(&i);
    assert!(
        p.suffix
            .contains("Handoff from the previous session:\nGoal: make report")
    );
    assert!(p.suffix.contains("Scope: Reports"));
    let budgets = ContextBudgets {
        total: 500,
        ..DEFAULT_CONTEXT_BUDGETS
    };
    let p = assemble_context(&i, budgets, &APPROX_TOKEN_ESTIMATOR);
    assert!(p.assembled_tokens <= 500);
}
#[test]
fn s_102b_the_brief_shows_the_users_own_words_after_the_scope() {
    let mut i = base();
    let t = i.task.as_mut().unwrap();
    t.scope = Some("Prepare the report.".into());
    t.user_words = vec![(
        "msg_000002".into(),
        "Use /srv/in/movements.csv for 2026-11-17 and email boss@example.test.".into(),
    )];
    let p = assemble(&i);
    let scope = p.suffix.find("Scope: Prepare the report.").unwrap();
    let words = p
        .suffix
        .find("- message msg_000002: Use /srv/in/movements.csv for 2026-11-17 and email boss@example.test.")
        .unwrap();
    assert!(scope < words, "{}", p.suffix);
}
#[test]
fn s_102f_the_pinned_skill_follows_the_brief_in_the_suffix_and_never_changes_the_prefix() {
    let without = assemble(&base());
    let mut i = base();
    i.pinned_skill = Some(ContextPinnedSkill {
        name: "quantity-report".into(),
        version: 2,
        inputs: vec![("movements".into(), "the day's movements".into())],
        outputs: vec![("report.csv".into(), "totals".into())],
        instructions: "Run it with chum.skill.run; never compute the totals yourself.".into(),
    });
    let p = assemble(&i);
    assert_eq!(p.prefix, without.prefix);
    assert_eq!(p.fingerprint, without.fingerprint);
    assert_eq!(p.assembled_tokens, without.assembled_tokens);
    let brief = p.suffix.find("# Task").unwrap();
    let skill = p.suffix.find("# Your task's skill: quantity-report@2").unwrap();
    assert!(brief < skill, "{}", p.suffix);
    assert!(p.suffix.contains("- movements: the day's movements"));
    assert!(p.suffix.contains("never compute the totals yourself."));
    // Long instructions are cut on a character and say so.
    i.pinned_skill.as_mut().unwrap().instructions = "é".repeat(MAX_LOADED_SKILL_UNITS + 10);
    let p = assemble(&i);
    assert!(p.suffix.contains("[…the skill's instructions were cut here]"));
    assert_eq!(p.suffix.matches('é').count(), MAX_LOADED_SKILL_UNITS);
}
