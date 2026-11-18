//! S-097 live cache replay, opt-in only and never part of `cargo xtask check`.
//!
//! Runs only with `OPENCHUMS_LIVE_ENGINE=1`, against the real bridge (`OPENCHUMS_LIVE_BRIDGE`, a release
//! build) and the ChatGPT sign-in stored in `OPENCHUMS_LIVE_HOME` (file secret store, generated key unless
//! `OPENCHUMS_SECRETS_PASSPHRASE` is set; the runtime on that home must be stopped). Inputs are synthetic: a
//! deterministic handbook of about 3,000 tokens (above OpenAI's 1,024-token caching threshold) as the stable
//! prefix, and questions whose answers it holds, so each turn's correctness is checked.
//!
//! The replay (SC-29, SC-30, ADR-0051): cold and warm same-model turns without a cache key and with one,
//! a same-prefix new continuation, a changed suffix, an effort change, Terra and Sol delegation and the
//! return to the base, a rotation-like successor, a changed prefix and a changed tool surface. For every
//! turn it records correctness, latency, the provider's token counters (cached tokens included), the model
//! it served and its quota windows. The evidence (`OPENCHUMS_LIVE_EVIDENCE`, default
//! `target/s-097-evidence.json`, relative to the repository root) is written before failures are asserted
//! and holds no credential.
use openchums_core::*;
use openchums_engine::*;
use openchums_protocol::*;
use serde_json::json;
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::Arc,
    time::Duration,
};

const PLAIN: &str = env!("CARGO_BIN_EXE_plain-mcp-server");
const GATEWAY_TOKEN: &str = "live-replay-gateway-token-0001";
const WORDS: &[&str] = &[
    "amber", "basalt", "cedar", "dune", "ember", "fjord", "garnet", "heron", "iris", "jasper", "kelp",
    "lagoon", "mesa", "nectar", "onyx", "prairie", "quartz", "reef", "sierra", "thistle", "umber", "vale",
    "willow", "yarrow", "zephyr",
];

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is required for the live replay"))
}

/// The code word of a handbook section.
fn code_word(section: usize) -> String {
    format!(
        "{}-{}",
        WORDS[section % WORDS.len()],
        WORDS[(section * 7 + 3) % WORDS.len()]
    )
}

/// The stable prefix: instructions and a synthetic handbook. `variant` changes one early sentence, which
/// changes the prefix from that point on (a prefix-version change).
fn handbook(variant: u32) -> String {
    let mut text = String::from(
        "You answer questions about the Lantern Warehouse handbook below. Reply with the requested code \
         word only, in lower case, with no other text.\n\n",
    );
    text += &format!("Handbook edition {variant}.\n\n");
    for s in 1..=60 {
        text += &format!(
            "Section {s}. Shelf row {s} holds crates numbered {} to {}. Crates in this row are counted every \
             morning and the count is written on the row's board. Damaged crates go to the inspection bay \
             near door {}. The code word for section {s} is {}.\n",
            s * 100,
            s * 100 + 99,
            s % 9 + 1,
            code_word(s)
        );
    }
    text
}

fn gateway(extra_tool: bool) -> (Child, String) {
    let mut cmd = Command::new(PLAIN);
    cmd.arg("--http")
        .env("PLAIN_HTTP_TOKEN", GATEWAY_TOKEN)
        .stdout(Stdio::piped());
    if extra_tool {
        cmd.env("PLAIN_EXTRA_TOOL", "1");
    }
    let mut child = cmd.spawn().unwrap();
    let mut url = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut url)
        .unwrap();
    (child, url.trim().to_owned())
}

/// A cache key in the runtime's format, derived from a label so the replay is repeatable.
fn key(label: &str) -> String {
    format!(
        "oc_{}",
        &sha256_hex(format!("s-097 replay {label}")).as_str()[..40]
    )
}

struct Turn {
    label: &'static str,
    /// What the turn measures, as SC-29/SC-30 name it.
    case: &'static str,
    session: usize,
    model: Option<ModelSelection>,
    key: Option<String>,
    section: usize,
    /// Extra words in the question (a changed suffix).
    padding: usize,
}

#[tokio::test(flavor = "multi_thread")]
async fn live_s097_cache_replay() {
    if std::env::var("OPENCHUMS_LIVE_ENGINE").as_deref() != Ok("1") {
        eprintln!("live replay not requested (set OPENCHUMS_LIVE_ENGINE=1)");
        return;
    }
    let home = std::path::PathBuf::from(env("OPENCHUMS_LIVE_HOME"));
    let passphrase = std::env::var("OPENCHUMS_SECRETS_PASSPHRASE").ok();
    let secrets: Arc<dyn SecretStore> = Arc::new(
        openchums_store::open_file_secret_store(home.join("secrets"), passphrase.as_deref())
            .expect("the home's file secret store opens")
            .0,
    );
    let base = std::env::var("OPENCHUMS_LIVE_BASE").unwrap_or("gpt-6-luna".into());
    let code = std::env::var("OPENCHUMS_LIVE_CODE").unwrap_or("gpt-6.1-terra".into());
    let analysis = std::env::var("OPENCHUMS_LIVE_ANALYSIS").unwrap_or("gpt-6.2-sol".into());
    let engine = BridgeEngine::new(BridgeConfig {
        program: env("OPENCHUMS_LIVE_BRIDGE").into(),
        extra_args: vec![],
        state_dir: home.join("engine/harness"),
        models: [
            (ModelFamily::Luna, &base),
            (ModelFamily::Terra, &code),
            (ModelFamily::Sol, &analysis),
        ]
        .iter()
        .map(|(family, id)| ConfiguredModel {
            family: *family,
            model_id: NonEmpty::new((*id).clone()).unwrap(),
        })
        .collect(),
        secrets: Some(secrets.clone()),
    });
    let caps = engine.capabilities().await.expect("capabilities");
    assert_eq!(
        caps.auth.state,
        AuthState::SignedIn,
        "sign in with `openchums signin` first"
    );
    let selection = |family, id: &str, effort: &str| ModelSelection {
        family,
        model_id: NonEmpty::new(id).unwrap(),
        effort: Effort::new(effort).unwrap(),
    };
    let luna = selection(ModelFamily::Luna, &base, "medium");
    let mut evidence = json!({
        "step": "S-097",
        "capabilities": {"cache": caps.cache, "usageMetrics": caps.usage_metrics, "models": caps.models},
        "prefixEstimatedTokens": APPROX_TOKEN_ESTIMATOR.estimate(&handbook(1)),
    });

    let (mut plain, plain_url) = gateway(false);
    let (mut extra, extra_url) = gateway(true);
    let workspace = tempfile::tempdir().unwrap();
    // Sessions: (prefix variant, gateway).
    let sessions: [(u32, &str); 7] = [
        (1, &plain_url), // 0: no key, cold then warm
        (1, &plain_url), // 1: no key, same prefix, new continuation
        (1, &plain_url), // 2: with key: warm, changed suffix, effort, delegation and return
        (1, &plain_url), // 3: with key, same prefix and key, fresh history (as after a rotation)
        (2, &plain_url), // 4: changed prefix
        (1, &extra_url), // 5: changed tool surface
        (1, &plain_url), // 6: with key, a second fresh continuation, to separate key from timing
    ];
    let k = key("base");
    let turns = vec![
        Turn {
            label: "A1",
            case: "cold, no key",
            session: 0,
            model: None,
            key: None,
            section: 7,
            padding: 0,
        },
        Turn {
            label: "A2",
            case: "warm append, no key",
            session: 0,
            model: None,
            key: None,
            section: 19,
            padding: 0,
        },
        Turn {
            label: "A3",
            case: "same prefix, new continuation, no key",
            session: 1,
            model: None,
            key: None,
            section: 23,
            padding: 0,
        },
        Turn {
            label: "B1",
            case: "cold, with key",
            session: 2,
            model: None,
            key: Some(k.clone()),
            section: 11,
            padding: 0,
        },
        Turn {
            label: "B2",
            case: "warm append, with key",
            session: 2,
            model: None,
            key: Some(k.clone()),
            section: 31,
            padding: 0,
        },
        Turn {
            label: "B3",
            case: "changed suffix, with key",
            session: 2,
            model: None,
            key: Some(k.clone()),
            section: 37,
            padding: 120,
        },
        Turn {
            label: "C1",
            case: "effort raised to high",
            session: 2,
            model: Some(selection(ModelFamily::Luna, &base, "high")),
            key: Some(k.clone()),
            section: 41,
            padding: 0,
        },
        Turn {
            label: "D1",
            case: "delegation to Terra",
            session: 2,
            model: Some(selection(ModelFamily::Terra, &code, "medium")),
            key: Some(key("terra")),
            section: 43,
            padding: 0,
        },
        Turn {
            label: "D2",
            case: "delegation to Sol",
            session: 2,
            model: Some(selection(ModelFamily::Sol, &analysis, "medium")),
            key: Some(key("sol")),
            section: 47,
            padding: 0,
        },
        Turn {
            label: "D3",
            case: "return to base",
            session: 2,
            model: Some(luna.clone()),
            key: Some(k.clone()),
            section: 53,
            padding: 0,
        },
        Turn {
            label: "E1",
            case: "rotation: same prefix and key, fresh history",
            session: 3,
            model: None,
            key: Some(k.clone()),
            section: 13,
            padding: 0,
        },
        Turn {
            label: "F1",
            case: "changed prefix",
            session: 4,
            model: None,
            key: Some(key("prefix-2")),
            section: 17,
            padding: 0,
        },
        Turn {
            label: "G1",
            case: "changed tool surface",
            session: 5,
            model: None,
            key: Some(key("tools-2")),
            section: 29,
            padding: 0,
        },
        Turn {
            label: "H1",
            case: "same prefix and key, fresh history, again",
            session: 6,
            model: None,
            key: Some(k.clone()),
            section: 59,
            padding: 0,
        },
    ];
    let mut live: BTreeMap<usize, Box<dyn EngineSession>> = BTreeMap::new();
    let mut records = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    for (n, t) in turns.iter().enumerate() {
        if let std::collections::btree_map::Entry::Vacant(slot) = live.entry(t.session) {
            let (variant, url) = sessions[t.session];
            let prefix = handbook(variant);
            let spec: SessionSpec = serde_json::from_value(json!({
                "sessionId": format!("ses_replay{:06}", t.session), "chumId": "chum_replay00001",
                "kind": "task", "model": luna,
                "prefix": {"text": prefix, "hash": sha256_hex(&prefix)},
                "gateway": {"url": url, "token": GATEWAY_TOKEN},
                "workspaceDir": workspace.path().to_str().unwrap()
            }))
            .unwrap();
            slot.insert(engine.start_session(spec).await.expect("session starts"));
        }
        let session = live.get(&t.session).unwrap();
        let mut question = format!("What is the code word for section {}?", t.section);
        if t.padding > 0 {
            question = format!(
                "{} {question}",
                "This question comes after a long note about the morning count. ".repeat(t.padding / 10)
            );
        }
        let input = TurnInput {
            turn_id: TurnId::new(format!("turn_replay{n:06}")).unwrap(),
            text: question,
            model: t.model.clone(),
            cache_key: t.key.as_ref().map(|k| Text::new(k.clone()).unwrap()),
        };
        let started = std::time::Instant::now();
        let result = tokio::time::timeout(Duration::from_secs(180), run_turn(session.as_ref(), input))
            .await
            .expect("the turn ends in time");
        let mut record = json!({
            "label": t.label, "case": t.case, "session": t.session,
            "model": t.model.as_ref().unwrap_or(&luna), "keySent": t.key.is_some(),
            "latencyMs": started.elapsed().as_millis() as u64,
        });
        match result {
            Ok(r) => {
                let answer = r.text.trim().trim_end_matches('.').to_lowercase();
                record["correct"] = json!(answer == code_word(t.section));
                record["status"] = json!(r.status);
                record["failure"] = serde_json::to_value(&r.failure).unwrap();
                record["usage"] = json!(
                    r.usage
                        .iter()
                        .map(|u| json!({
                            "usage": u.usage, "servedModel": u.served_model, "quota": u.quota,
                        }))
                        .collect::<Vec<_>>()
                );
                let first = r.usage.first().map(|u| &u.usage);
                record["inputTokens"] = json!(first.and_then(|u| u.input_tokens).map(|n| n.get()));
                record["cachedTokens"] = json!(first.and_then(|u| u.cached_input_tokens).map(|n| n.get()));
                if answer != code_word(t.section) {
                    failures.push(format!(
                        "{} answered {:?}, expected {}",
                        t.label,
                        r.text,
                        code_word(t.section)
                    ));
                }
            }
            Err(e) => {
                failures.push(format!("{} failed: {}", t.label, e.message()));
                record["error"] = json!(e.message());
            }
        }
        records.push(record);
    }
    for (_, s) in live {
        let _ = s.close().await;
    }
    for g in [&mut plain, &mut extra] {
        let _ = g.kill();
        let _ = g.wait();
    }

    // What the counters show: reuse on eligible unchanged same-model prefixes, with and without the key.
    let cached = |label: &str| {
        records
            .iter()
            .find(|r| r["label"] == label)
            .and_then(|r| r["cachedTokens"].as_u64())
    };
    let reported = records.iter().any(|r| r["cachedTokens"].is_u64());
    let eligible = ["A2", "A3", "B2", "B3", "D3", "E1", "H1"];
    let reused: Vec<&str> = eligible
        .iter()
        .copied()
        .filter(|l| cached(l).is_some_and(|c| c > 0))
        .collect();
    let missed: Vec<&str> = eligible
        .iter()
        .copied()
        .filter(|l| cached(l) == Some(0))
        .collect();
    evidence["turns"] = json!(records);
    evidence["summary"] = json!({
        "cachedCounterReported": reported,
        "eligibleTurns": eligible,
        "reusedOn": reused,
        "missedOn": missed,
        "keyAccepted": records.iter().filter(|r| r["keySent"] == true).all(|r| r["status"] == "completed"),
        "withoutKey": {"A2": cached("A2"), "A3": cached("A3")},
        "withKey": {"B2": cached("B2"), "B3": cached("B3"), "D3": cached("D3"), "E1": cached("E1"), "H1": cached("H1")},
        "boundaries": {"C1": cached("C1"), "D1": cached("D1"), "D2": cached("D2"), "F1": cached("F1"), "G1": cached("G1")},
    });
    if !reported {
        failures.push("the provider reported no cached-token counter".into());
    } else if reused.is_empty() {
        failures.push("no cache reuse on any eligible unchanged same-model prefix".into());
    }
    evidence["failures"] = json!(failures);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let path =
        root.join(std::env::var("OPENCHUMS_LIVE_EVIDENCE").unwrap_or("target/s-097-evidence.json".into()));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, serde_json::to_string_pretty(&evidence).unwrap()).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    for secret in [
        "accessToken",
        "refreshToken",
        "idToken",
        "access_token",
        "refresh_token",
    ] {
        assert!(!text.contains(secret));
    }
    eprintln!("evidence written to {}", path.display());
    assert!(failures.is_empty(), "{failures:#?}");
}
