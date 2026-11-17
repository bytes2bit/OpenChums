use openchums_protocol::*;
use serde_json::{Value, json};
pub fn at(n: i64) -> EpochMs {
    EpochMs::new(n).unwrap()
}
pub fn decode<T: serde::de::DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).unwrap()
}
pub fn task() -> Task {
    decode(
        json!({"id":"task_000001","chumId":"chum_000001","idempotencyKey":"test","title":"Daily report","state":"ready","leases":[],"budget":{},"routePolicy":{},"createdAt":0,"updatedAt":0}),
    )
}
pub fn content() -> crate::ActionContent {
    decode(
        json!({"tool":"mail.send","account":"acct:mail:work","destination":"boss@example.test","payload":{"subject":"Daily report","attachments":[{"name":"q.xlsx","sha256":"a".repeat(64)}],"body":"Attached."}}),
    )
}
pub fn action() -> Action {
    let c = content();
    decode(
        json!({"id":"act_000001","chumId":"chum_000001","taskId":"task_000001","sessionId":"ses_000001","tool":"mail.send","effectClass":"external.irreversible","account":"acct:mail:work","destination":"boss@example.test","payloadHash":crate::payload_hash(&c),"idempotencyKey":"openchums-act_000001","state":"awaiting_approval","tainted":false,"createdAt":0,"updatedAt":0}),
    )
}
pub fn approval() -> Approval {
    decode(
        json!({"payloadHash":crate::payload_hash(&content()),"clientId":"client_000001","approvedAt":0,"expiresAt":86400000}),
    )
}
pub fn grant() -> Grant {
    decode(
        json!({"id":"grant_000001","chumId":"chum_000001","tool":"mail.send","constraints":{"destinations":["boss@example.test"],"account":"acct:mail:work"},"effectCeiling":"external.irreversible","expiresAt":1000000000,"dailyLimit":2,"allowTainted":false,"createdByClientId":"client_000001","createdAt":0}),
    )
}
pub fn skill() -> SkillVersion {
    decode(
        json!({"chumId":"chum_000001","name":"quantity-report","version":1,"contentHash":"d".repeat(64),"status":"provisional","createdAt":0,"meta":{"description":"Daily quantity report","inputs":[],"outputs":[],"checks":[{"name":"totals","description":"Totals reconcile"},{"name":"period","description":"Period is correct"}],"neededTools":["files.read"],"statusHistory":[{"status":"draft","at":0}],"provenance":[]}}),
    )
}
