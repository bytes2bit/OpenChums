//! The Client API endpoint (SPEC §12.1, §12.2, ADR-0027) over a real WebSocket against a real store.
use futures_util::{SinkExt, StreamExt};
use openchums_client_api::*;
use openchums_protocol::*;
use openchums_testkit::*;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest, http::HeaderValue},
};

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

struct Fixture {
    s: Scenario,
    feed: Arc<ChangeFeed>,
    registry: Arc<ClientRegistry>,
    api: ClientApi,
    chum: Chum,
    token: String,
}

fn local() -> AuditActor {
    AuditActor {
        kind: AuditActorKind::Runtime,
        id: None,
    }
}

async fn fixture() -> Fixture {
    let s = start_scenario(ScenarioOptions::default()).unwrap();
    let chum = s.add_chum().unwrap();
    let feed = ChangeFeed::new(s.repos.stream.clone(), s.clock.clone());
    let registry = ClientRegistry::new(ClientRegistryDeps {
        tx: Arc::new(s.db.clone()),
        clients: s.repos.clients.clone(),
        audit: s.repos.audit.clone(),
        ids: s.ids.clone(),
        clock: s.clock.clone(),
    });
    let (_, token) = registry.pair("Laptop", &local()).unwrap();
    let api = ClientApi::start(ClientApiOptions {
        listen: "127.0.0.1:0".parse().unwrap(),
        allowed_hosts: vec![],
        deps: ClientApiDeps {
            registry: registry.clone(),
            feed: feed.clone(),
            chums: s.repos.chums.clone(),
        },
        methods: MethodTable::new(),
    })
    .await
    .unwrap();
    Fixture {
        s,
        feed,
        registry,
        api,
        chum,
        token,
    }
}

async fn try_connect(url: &str, token: Option<&str>, host: Option<&str>) -> Result<Ws, u16> {
    let mut request = url.into_client_request().unwrap();
    if let Some(t) = token {
        request.headers_mut().insert(
            "authorization",
            HeaderValue::from_str(&format!("Bearer {t}")).unwrap(),
        );
    }
    if let Some(h) = host {
        request
            .headers_mut()
            .insert("host", HeaderValue::from_str(h).unwrap());
    }
    match connect_async(request).await {
        Ok((ws, _)) => Ok(ws),
        Err(tokio_tungstenite::tungstenite::Error::Http(r)) => Err(r.status().as_u16()),
        Err(e) => panic!("unexpected connection error: {e}"),
    }
}

async fn connect(f: &Fixture) -> Ws {
    try_connect(f.api.url(), Some(&f.token), None).await.unwrap()
}

/// The next text message as JSON, or None if the socket closed or nothing arrived in time.
async fn next(ws: &mut Ws, wait: Duration) -> Option<Value> {
    loop {
        match tokio::time::timeout(wait, ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => return Some(serde_json::from_str(t.as_str()).unwrap()),
            Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
            _ => return None,
        }
    }
}

async fn send(ws: &mut Ws, v: Value) {
    ws.send(Message::Text(v.to_string().into())).await.unwrap();
}

/// Send a request and return its response; notifications that arrive first are returned too.
async fn rpc(ws: &mut Ws, id: i64, method: &str, params: Value) -> (Value, Vec<Value>) {
    send(
        ws,
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
    )
    .await;
    let mut notes = vec![];
    loop {
        let v = next(ws, Duration::from_secs(5)).await.expect("a response");
        if v["id"] == json!(id) {
            return (v, notes);
        }
        notes.push(v);
    }
}

/// Collect `event` notifications until `n` arrived, then make sure no further one follows quickly.
async fn events(ws: &mut Ws, mut have: Vec<Value>, n: usize) -> Vec<u64> {
    while have.len() < n {
        have.push(next(ws, Duration::from_secs(5)).await.expect("an event"));
    }
    assert!(
        next(ws, Duration::from_millis(150)).await.is_none(),
        "no extra events"
    );
    have.iter()
        .map(|v| {
            assert_eq!(v["method"], "event");
            v["params"]["seq"].as_u64().unwrap()
        })
        .collect()
}

fn publish(f: &Fixture, n: usize) {
    for i in 0..n {
        f.feed
            .publish(
                &f.chum.id,
                "task.updated",
                json!({"i": i}).as_object().unwrap().clone(),
            )
            .unwrap();
    }
}

#[tokio::test]
async fn reconnecting_with_a_sequence_number_receives_exactly_the_missed_events() {
    let f = fixture().await;
    publish(&f, 3);
    let mut phone = connect(&f).await;
    let (r, notes) = rpc(
        &mut phone,
        1,
        "events.subscribe",
        json!({"chumId": f.chum.id, "afterSeq": 0}),
    )
    .await;
    assert_eq!(r["result"], json!({"chumId": f.chum.id, "latestSeq": 3}));
    assert!(notes.is_empty(), "the response precedes every event");
    assert_eq!(events(&mut phone, vec![], 3).await, vec![1, 2, 3]);
    // Live events follow in order.
    publish(&f, 2);
    assert_eq!(events(&mut phone, vec![], 2).await, vec![4, 5]);
    // The client goes away; three events happen meanwhile.
    phone.close(None).await.unwrap();
    drop(phone);
    publish(&f, 3);
    let mut laptop = connect(&f).await;
    let (r, _) = rpc(
        &mut laptop,
        2,
        "events.subscribe",
        json!({"chumId": f.chum.id, "afterSeq": 5}),
    )
    .await;
    assert_eq!(r["result"]["latestSeq"], 8);
    // Exactly the missed events: none before, none twice, no gap.
    assert_eq!(events(&mut laptop, vec![], 3).await, vec![6, 7, 8]);
    publish(&f, 1);
    let got = next(&mut laptop, Duration::from_secs(5)).await.unwrap();
    assert_eq!(got["params"]["seq"], 9);
    assert_eq!(got["params"]["kind"], "task.updated");
    assert_eq!(got["params"]["chumId"], json!(f.chum.id));
    // Resuming at the head sends nothing until something happens.
    let mut tablet = connect(&f).await;
    rpc(
        &mut tablet,
        3,
        "events.subscribe",
        json!({"chumId": f.chum.id, "afterSeq": 9}),
    )
    .await;
    assert!(next(&mut tablet, Duration::from_millis(150)).await.is_none());
}

#[tokio::test]
async fn concurrent_publishers_reach_a_subscriber_gap_free_and_in_order() {
    let f = fixture().await;
    let mut ws = connect(&f).await;
    rpc(
        &mut ws,
        1,
        "events.subscribe",
        json!({"chumId": f.chum.id, "afterSeq": 0}),
    )
    .await;
    let threads: Vec<_> = (0..4)
        .map(|_| {
            let feed = f.feed.clone();
            let chum = f.chum.id.clone();
            std::thread::spawn(move || {
                for _ in 0..25 {
                    feed.publish(&chum, "task.updated", Default::default()).unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(
        events(&mut ws, vec![], 100).await,
        (1..=100).collect::<Vec<u64>>()
    );
}

#[tokio::test]
async fn subscriptions_are_scoped_to_their_chum_and_can_be_stopped() {
    let f = fixture().await;
    let other = f.s.add_chum().unwrap();
    let mut ws = connect(&f).await;
    rpc(
        &mut ws,
        1,
        "events.subscribe",
        json!({"chumId": f.chum.id, "afterSeq": 0}),
    )
    .await;
    f.feed
        .publish(&other.id, "chum.updated", Default::default())
        .unwrap();
    publish(&f, 1);
    let got = events(&mut ws, vec![], 1).await;
    assert_eq!(got, vec![1]);
    let (r, _) = rpc(&mut ws, 2, "events.unsubscribe", json!({"chumId": f.chum.id})).await;
    assert_eq!(r["result"], json!({"ok": true}));
    publish(&f, 1);
    assert!(next(&mut ws, Duration::from_millis(150)).await.is_none());
    let (r, _) = rpc(
        &mut ws,
        3,
        "events.subscribe",
        json!({"chumId": "chum_404404", "afterSeq": 0}),
    )
    .await;
    assert_eq!(r["error"]["code"], rpc_code::APPLICATION_ERROR);
    assert_eq!(r["error"]["data"]["code"], "not_found");
}

#[tokio::test]
async fn inv_04_only_a_paired_token_on_a_local_host_opens_the_api() {
    let f = fixture().await;
    let url = f.api.url();
    assert_eq!(try_connect(url, None, None).await.err(), Some(401));
    assert_eq!(try_connect(url, Some("not-a-token"), None).await.err(), Some(401));
    // A rebinding page arrives with a foreign Host; refused before credentials are considered.
    assert_eq!(
        try_connect(url, Some(&f.token), Some("evil.example")).await.err(),
        Some(403)
    );
    let port = f.api.addr().port();
    assert!(
        try_connect(url, Some(&f.token), Some(&format!("localhost:{port}")))
            .await
            .is_ok()
    );
    // A query-string token is not a credential.
    let with_query = format!("{url}?token={}", f.token);
    assert_eq!(try_connect(&with_query, None, None).await.err(), Some(401));
}

#[tokio::test]
async fn inv_05_clients_are_paired_listed_and_revoked_and_tokens_are_never_stored() {
    let f = fixture().await;
    let mut laptop = connect(&f).await;
    let (r, _) = rpc(&mut laptop, 1, "client.pair", json!({"name": "Phone"})).await;
    let phone_token = r["result"]["token"].as_str().unwrap().to_owned();
    let phone_id = r["result"]["client"]["id"].as_str().unwrap().to_owned();
    assert!(r["result"]["client"].get("tokenHash").is_none());
    let mut phone = try_connect(f.api.url(), Some(&phone_token), None).await.unwrap();
    let (r, _) = rpc(&mut phone, 1, "client.list", json!({})).await;
    let names: Vec<_> = r["result"]["clients"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, ["Laptop", "Phone"]);
    // The database holds the hash, never the token (INV-05).
    let mut bytes = std::fs::read(&f.s.home.database).unwrap();
    let wal = f.s.home.database.with_extension("db-wal");
    bytes.extend(std::fs::read(&wal).unwrap_or_default());
    let db = String::from_utf8_lossy(&bytes);
    assert!(!db.contains(&phone_token) && !db.contains(&f.token));
    assert!(db.contains(token_hash(&phone_token).as_str()));
    // Revoking closes the phone's open connection and refuses its token from then on.
    let (r, _) = rpc(&mut laptop, 2, "client.revoke", json!({"clientId": phone_id})).await;
    assert_eq!(r["result"], json!({"ok": true}));
    let closed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match phone.next().await {
                Some(Ok(Message::Close(frame))) => return frame.map(|f| u16::from(f.code)),
                Some(Ok(_)) => continue,
                _ => return None,
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(closed, Some(1008));
    assert_eq!(
        try_connect(f.api.url(), Some(&phone_token), None).await.err(),
        Some(401)
    );
    // The laptop is unaffected; pairing and revocation are audited with the acting client.
    let (r, _) = rpc(&mut laptop, 3, "client.list", json!({})).await;
    assert!(r["result"]["clients"][1]["revokedAt"].is_number());
    let audit = f.s.repos.audit.list(None).unwrap();
    let verbs: Vec<_> = audit.iter().map(|a| a.what.as_str()).collect();
    assert_eq!(verbs, ["client.pair", "client.pair", "client.revoke"]);
    assert_eq!(audit[2].actor.kind, AuditActorKind::Client);
    assert!(f.registry.authenticate(&phone_token).unwrap().is_none());
}

#[tokio::test]
async fn json_rpc_errors_follow_the_specification_and_echo_no_content() {
    let f = fixture().await;
    let mut ws = connect(&f).await;
    ws.send(Message::Text("{not json".into())).await.unwrap();
    let v = next(&mut ws, Duration::from_secs(5)).await.unwrap();
    assert_eq!(
        v,
        json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error: not valid JSON."}})
    );
    // Malformed Unicode is a parse error, not repaired (D-37).
    ws.send(Message::Text(
        r#"{"jsonrpc":"2.0","id":1,"method":"client.pair","params":{"name":"\ud800"}}"#.into(),
    ))
    .await
    .unwrap();
    assert_eq!(
        next(&mut ws, Duration::from_secs(5)).await.unwrap()["error"]["code"],
        -32700
    );
    send(
        &mut ws,
        json!({"jsonrpc": "1.0", "id": 2, "method": "client.list"}),
    )
    .await;
    let v = next(&mut ws, Duration::from_secs(5)).await.unwrap();
    assert_eq!(
        (v["id"].clone(), v["error"]["code"].clone()),
        (json!(2), json!(-32600))
    );
    send(
        &mut ws,
        json!({"jsonrpc": "2.0", "id": 3, "method": "client.list", "extra": 1}),
    )
    .await;
    assert_eq!(
        next(&mut ws, Duration::from_secs(5)).await.unwrap()["error"]["code"],
        -32600
    );
    let (v, _) = rpc(&mut ws, 4, "no.such", json!({})).await;
    assert_eq!(v["error"]["code"], -32601);
    // Invalid params name the place, never the value that was sent.
    let secret_looking = "sk-should-not-echo";
    let (v, _) = rpc(&mut ws, 5, "client.revoke", json!({"clientId": secret_looking})).await;
    assert_eq!(v["error"]["code"], -32602);
    assert!(!v.to_string().contains(secret_looking), "{v}");
    assert!(v["error"]["message"].as_str().unwrap().contains("clientId"));
    // A wrong type is the case where a decoder would quote the input; the message must not.
    let (v, _) = rpc(
        &mut ws,
        51,
        "events.subscribe",
        json!({"chumId": f.chum.id, "afterSeq": secret_looking}),
    )
    .await;
    assert_eq!(v["error"]["code"], -32602);
    assert!(!v.to_string().contains(secret_looking), "{v}");
    let (v, _) = rpc(&mut ws, 6, "client.list", json!([1])).await;
    assert_eq!(v["error"]["code"], -32602);
    // Omitted params mean an empty object; unknown parameters are refused.
    send(
        &mut ws,
        json!({"jsonrpc": "2.0", "id": 7, "method": "client.list"}),
    )
    .await;
    assert!(next(&mut ws, Duration::from_secs(5)).await.unwrap()["result"]["clients"].is_array());
    let (v, _) = rpc(&mut ws, 8, "client.list", json!({"all": true})).await;
    assert_eq!(v["error"]["code"], -32602);
    // A notification gets no response; a batch gets one array of the requests' responses.
    send(&mut ws, json!({"jsonrpc": "2.0", "method": "client.list"})).await;
    send(
        &mut ws,
        json!([
            {"jsonrpc": "2.0", "id": 9, "method": "client.list"},
            {"jsonrpc": "2.0", "method": "client.list"},
            {"jsonrpc": "2.0", "id": 10, "method": "events.subscribe", "params": {"chumId": f.chum.id, "afterSeq": 0}},
        ]),
    )
    .await;
    let batch = next(&mut ws, Duration::from_secs(5)).await.unwrap();
    let batch = batch.as_array().unwrap();
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0]["id"], 9);
    assert_eq!(
        (batch[1]["id"].clone(), batch[1]["error"]["code"].clone()),
        (json!(10), json!(-32600))
    );
    send(&mut ws, json!([])).await;
    assert_eq!(
        next(&mut ws, Duration::from_secs(5)).await.unwrap()["error"]["code"],
        -32600
    );
    // Binary frames end the connection.
    ws.send(Message::Binary(vec![1, 2, 3].into())).await.unwrap();
    let closed = loop {
        match tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
        {
            Some(Ok(Message::Close(frame))) => break frame.map(|f| u16::from(f.code)),
            Some(Ok(_)) => continue,
            _ => break None,
        }
    };
    assert_eq!(closed, Some(1003));
}

#[tokio::test]
async fn stopping_the_api_closes_connections() {
    let f = fixture().await;
    let mut ws = connect(&f).await;
    rpc(&mut ws, 1, "client.list", json!({})).await;
    f.api.stop().await;
    let closed = loop {
        match tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .unwrap()
        {
            Some(Ok(Message::Close(frame))) => break frame.map(|f| u16::from(f.code)),
            Some(Ok(_)) => continue,
            _ => break None,
        }
    };
    assert_eq!(closed, Some(1001));
}

#[tokio::test]
async fn registered_methods_receive_the_authenticated_caller() {
    let s = start_scenario(ScenarioOptions::default()).unwrap();
    let registry = ClientRegistry::new(ClientRegistryDeps {
        tx: Arc::new(s.db.clone()),
        clients: s.repos.clients.clone(),
        audit: s.repos.audit.clone(),
        ids: s.ids.clone(),
        clock: s.clock.clone(),
    });
    let (record, token) = registry.pair("Laptop", &local()).unwrap();
    let mut methods = MethodTable::new();
    methods.add::<ClientListMethod, _, _>(|caller, _| async move {
        // A stand-in handler: echoes who called through the client list shape.
        Ok(ClientList {
            clients: vec![ClientInfo {
                id: caller.client_id,
                name: Text::new("echo").unwrap(),
                created_at: EpochMs::new(0).unwrap(),
                revoked_at: None,
            }],
        })
    });
    let api = ClientApi::start(ClientApiOptions {
        listen: "127.0.0.1:0".parse().unwrap(),
        allowed_hosts: vec![],
        deps: ClientApiDeps {
            registry,
            feed: ChangeFeed::new(s.repos.stream.clone(), s.clock.clone()),
            chums: s.repos.chums.clone(),
        },
        methods,
    })
    .await
    .unwrap();
    let mut ws = try_connect(api.url(), Some(&token), None).await.unwrap();
    let (v, _) = rpc(&mut ws, 1, "client.list", json!({})).await;
    assert_eq!(v["result"]["clients"][0]["id"], json!(record.id));
}
