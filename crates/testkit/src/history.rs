//! A deterministic generator of synthetic, unrelated history for a Chum (S-095, SC-12): memory records
//! about made-up subjects and archived sessions with short transcripts. Its vocabulary shares no content
//! word with the routines the scenarios run, so anything it adds to a context packet is a leak of history
//! size into context size (INV-06), not a relevant retrieval.
use openchums_core::*;
use openchums_protocol::*;
use serde_json::json;

/// What to generate.
#[derive(Clone, Copy, Debug)]
pub struct HistorySpec {
    pub memories: usize,
    pub archived_sessions: usize,
    pub messages_per_session: usize,
    /// Varies the generated text; the same seed gives the same history.
    pub seed: u64,
}

/// What was generated.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GeneratedHistory {
    pub memories: usize,
    pub sessions: Vec<SessionId>,
    pub messages: usize,
}

const NOUNS: &[&str] = &[
    "lighthouse",
    "orchard",
    "glacier",
    "violin",
    "harbor",
    "meadow",
    "canyon",
    "lantern",
    "falcon",
    "quarry",
    "tundra",
    "saffron",
    "marble",
    "compass",
    "pelican",
    "cobalt",
    "juniper",
    "obsidian",
    "tapestry",
    "walnut",
];
const VERBS: &[&str] = &[
    "faces", "borders", "shelters", "outlasts", "echoes", "mirrors", "precedes", "follows", "guards",
    "frames",
];

/// A small deterministic generator (SplitMix64), so the history needs no randomness crate.
struct Words(u64);
impl Words {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn pick(&mut self, from: &[&'static str]) -> &'static str {
        from[(self.next() % from.len() as u64) as usize]
    }
    fn sentence(&mut self, n: usize) -> String {
        format!(
            "The {} near {} {} the {} of {}.",
            self.pick(NOUNS),
            self.pick(NOUNS),
            self.pick(VERBS),
            self.pick(NOUNS),
            n
        )
    }
}

/// Write the history into the store in one transaction: memory records (`chum` scope, varied labels,
/// distinct subjects) and sessions that ended `age_ms` before `now`, archived, each with a transcript.
pub fn generate_history(
    repos: &openchums_store::Repositories,
    tx: &dyn Transactor,
    ids: &dyn IdGen,
    chum: &ChumId,
    now: EpochMs,
    age_ms: i64,
    spec: HistorySpec,
) -> PortResult<GeneratedHistory> {
    let mut words = Words(spec.seed);
    let mut out = GeneratedHistory::default();
    let ended = EpochMs::new(now.get().saturating_sub(age_ms)).expect("past time");
    let labels = [
        "observed",
        "user_stated",
        "external_claim",
        "inferred",
        "forecast",
    ];
    let invalid =
        |_| ErrorEnvelope::new(ErrorCode::Internal, "generated history is invalid").expect("message");
    tx.transaction(&mut || {
        for n in 0..spec.memories {
            let record: MemoryRecord = serde_json::from_value(json!({
                "id": ids.next::<MemoryId>().map_err(|_| invalid(()))?,
                "chumId": chum, "kind": "fact", "subjectKey": format!("history.item{n}"),
                "statement": words.sentence(n), "epistemic": labels[n % labels.len()],
                "provenance": [{"kind": "session", "ref": "ses_history"}], "scope": "chum",
                "createdAt": ended}))
            .map_err(|_| invalid(()))?;
            repos.memories.apply(&MemoryWrite::Insert {
                record,
                supersedes: None,
            })?;
            out.memories += 1;
        }
        for _ in 0..spec.archived_sessions {
            let id = ids.next::<SessionId>().map_err(|_| invalid(()))?;
            let session = plan_session(id, chum, SessionKind::Conversation, None, None, ended);
            repos.sessions.insert(&session)?;
            for m in 0..spec.messages_per_session {
                let message: Message = serde_json::from_value(json!({
                    "id": ids.next::<MessageId>().map_err(|_| invalid(()))?, "chumId": chum, "seq": 1,
                    "sessionId": session.id, "role": if m % 2 == 0 { "user" } else { "chum" },
                    "content": {"text": words.sentence(m)}, "createdAt": ended}))
                .map_err(|_| invalid(()))?;
                repos.messages.append(&message)?;
                out.messages += 1;
            }
            let closed = transition_session(&session, SessionState::Closed, ended)?;
            repos
                .sessions
                .update(&transition_session(&closed, SessionState::Archived, ended)?)?;
            out.sessions.push(session.id.clone());
        }
        Ok(())
    })?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_seed_gives_the_same_text_and_the_vocabulary_avoids_routine_words() {
        let a: Vec<String> = (0..50)
            .map({
                let mut w = Words(7);
                move |n| w.sentence(n)
            })
            .collect();
        let b: Vec<String> = (0..50)
            .map({
                let mut w = Words(7);
                move |n| w.sentence(n)
            })
            .collect();
        assert_eq!(a, b);
        for s in &a {
            for word in ["report", "daily", "inputs", "statements", "arrive", "prepare"] {
                assert!(!s.to_lowercase().contains(word), "{s}");
            }
        }
    }
}
