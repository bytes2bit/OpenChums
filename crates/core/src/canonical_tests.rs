use super::*;
use crate::domain_test_helpers::*;
use serde_json::{Value, json};
#[test]
fn oracle_canonical_0() {
    let input: Value = serde_json::from_str(r###"null"###).unwrap();
    assert_eq!(canonical_json(&input), "null");
    assert_eq!(
        hash_canonical(&input).as_str(),
        "74234e98afe7498fb5daf1f36ac2d78acc339464f950703b8c019892f982b90b"
    );
}
#[test]
fn oracle_canonical_1() {
    let input: Value = serde_json::from_str(r###"{}"###).unwrap();
    assert_eq!(canonical_json(&input), "{}");
    assert_eq!(
        hash_canonical(&input).as_str(),
        "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a"
    );
}
#[test]
fn oracle_canonical_2() {
    let input: Value = serde_json::from_str(r###"{"b": 2, "a": 1}"###).unwrap();
    assert_eq!(canonical_json(&input), "{\"a\":1,\"b\":2}");
    assert_eq!(
        hash_canonical(&input).as_str(),
        "43258cff783fe7036d8a43033f830adfc60ec037382473548ac742b888292777"
    );
}
#[test]
fn oracle_canonical_3() {
    let input:Value=serde_json::from_str(r###"{"nested": {"z": [null, 0, 1e-07, 1e-06, 100000000000000000000, 1e+21, 1e+23], "a": "line\n\""}, "text": "é 😀"}"###).unwrap();
    assert_eq!(
        canonical_json(&input),
        "{\"nested\":{\"a\":\"line\\n\\\"\",\"z\":[null,0,1e-7,0.000001,100000000000000000000,1e+21,1e+23]},\"text\":\"é 😀\"}"
    );
    assert_eq!(
        hash_canonical(&input).as_str(),
        "43544852f7edeba92276a1448a68e48535f2e2a83cc6e5fc21a20e29ead25672"
    );
}
#[test]
fn oracle_canonical_4() {
    let input: Value = serde_json::from_str(r###"{"2": 4, "10": 3, "": 1, "𐀀": 2}"###).unwrap();
    assert_eq!(canonical_json(&input), "{\"10\":3,\"2\":4,\"𐀀\":2,\"\":1}");
    assert_eq!(
        hash_canonical(&input).as_str(),
        "ba8332c19a8fae34efb6ba4cb5ef1f8f4e6c988ed34381af397d9688cb0e42fb"
    );
}
#[test]
fn oracle_canonical_5() {
    let input: Value = serde_json::from_str(r###"{"n": 9007199254740992}"###).unwrap();
    assert_eq!(canonical_json(&input), "{\"n\":9007199254740992}");
    assert_eq!(
        hash_canonical(&input).as_str(),
        "66c87d9cb3014e05a11baa97df62282d89d425f22ee15816577c84534e2ef1bb"
    );
}
#[test]
fn oracle_canonical_6() {
    let input: Value = serde_json::from_str(r###"{"n": 1.2345e-06}"###).unwrap();
    assert_eq!(canonical_json(&input), "{\"n\":0.0000012345}");
    assert_eq!(
        hash_canonical(&input).as_str(),
        "4c1bc683747fb59003a9e3b97280d0a10e13e9f60b086b1618f026bbe1468979"
    );
}
#[test]
fn oracle_canonical_7() {
    let input: Value = serde_json::from_str(r###"{"n": 1.2345678901234568e+30}"###).unwrap();
    assert_eq!(canonical_json(&input), "{\"n\":1.2345678901234568e+30}");
    assert_eq!(
        hash_canonical(&input).as_str(),
        "20a819c76569a7630f26414458d649efb2c6935cecaf3f6f3e5382826e6c84df"
    );
}
#[test]
fn oracle_payload_0() {
    let c:crate::ActionContent=decode(serde_json::from_str(r###"{"tool": "mail.send", "account": "acct:work", "destination": "boss@example.test", "payload": {"subject": "Report", "text": "Ready"}}"###).unwrap());
    assert_eq!(serde_json::to_value(crate::payload_document(&c)).unwrap(),serde_json::from_str::<Value>(r###"{"v": 1, "tool": "mail.send", "account": "acct:work", "destination": "boss@example.test", "payload": {"subject": "Report", "text": "Ready"}}"###).unwrap());
    assert_eq!(
        crate::payload_hash(&c).as_str(),
        "73d10170b29230a0fd7bc2278dd83d1b11714eff40d9cc51c3c0f1c4ee8f70c6"
    );
    assert_eq!(crate::content_of_document(&crate::payload_document(&c)), c);
}
#[test]
fn oracle_payload_1() {
    let c: crate::ActionContent = decode(
        serde_json::from_str(
            r###"{"tool": "files.write", "payload": {"n": 1e+21, "path": "report.xlsx"}}"###,
        )
        .unwrap(),
    );
    assert_eq!(serde_json::to_value(crate::payload_document(&c)).unwrap(),serde_json::from_str::<Value>(r###"{"v": 1, "tool": "files.write", "account": null, "destination": null, "payload": {"n": 1e+21, "path": "report.xlsx"}}"###).unwrap());
    assert_eq!(
        crate::payload_hash(&c).as_str(),
        "cb55f0e65ce4315e9f76503fcaa2f9152d3695d5198d42391f60501b5e09495b"
    );
    assert_eq!(crate::content_of_document(&crate::payload_document(&c)), c);
}
#[test]
fn key_order_and_json_only_boundary() {
    assert_eq!(
        canonical_json(&json!({"b":1,"a":[true,null,"x"]})),
        r#"{"a":[true,null,"x"],"b":1}"#
    );
    assert!(serde_json::from_str::<Value>("{\"n\":NaN}").is_err());
    assert!(serde_json::from_str::<Value>("{\"s\":\"\\ud800\"}").is_err());
}
#[test]
fn negative_zero_matches_javascript() {
    assert_eq!(canonical_json(&json!(-0.0)), "0");
}
