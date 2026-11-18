//! The scenario harness drives the composed daemon through the typed client SDK (S-075): method names,
//! parameters and results come from the protocol's method table, events arrive typed.
mod common;
use common::*;
use openchums_client_sdk::ClientError;
use openchums_engine::*;
use openchums_protocol::*;
use std::{sync::Arc, time::Duration};

#[tokio::test]
async fn the_scenario_harness_drives_the_runtime_through_the_typed_sdk() {
    let l = local_daemon(|o| o.engine = Some(Arc::new(FakeEngine::new(FakeEngineOptions::default())))).await;
    let c = l.sdk().await;
    let info = c.call::<RuntimeInfoMethod>(NoParams {}).await.unwrap();
    assert!(info.engine);
    let chum = c
        .call::<ChumCreate>(ChumCreateParams {
            name: Text::new("Ledger").unwrap(),
            timezone: TimeZone::new("Europe/Paris").unwrap(),
            locale: Locale::new("fr-FR").unwrap(),
            appearance: None,
        })
        .await
        .unwrap();
    let sub = c.subscribe(&chum.id, 0).await.unwrap();
    assert_eq!(sub.chum_id, chum.id);
    let created = c.next_event(Duration::from_secs(5)).await.unwrap();
    assert_eq!(created.kind.as_str(), "chum.created");

    let sent = c
        .call::<ConversationSend>(ConversationSendParams {
            chum_id: chum.id.clone(),
            text: Text::new("Hello").unwrap(),
            task_id: None,
        })
        .await
        .unwrap();
    assert_eq!(sent.route, ConversationRoute::Session);
    let reply = loop {
        let e = c
            .event_of("message.created", Duration::from_secs(10))
            .await
            .unwrap();
        let m: Message = serde_json::from_value(e.data["message"].clone()).unwrap();
        if m.role == MessageRole::Chum {
            break m;
        }
    };
    assert_eq!(reply.session_id, sent.session_id);

    // Runtime refusals arrive typed, with their plain-language envelope.
    let err = c
        .call::<TaskGet>(TaskRef {
            task_id: TaskId::new("task_404404").unwrap(),
        })
        .await
        .unwrap_err();
    assert_eq!(err.code(), Some(ErrorCode::NotFound));
    assert!(err.to_string().contains("does not exist"), "{err}");

    // A revoked client is cut off.
    let token = l.pair("Phone");
    let phone = l.sdk_as(&token).await;
    let clients = c.call::<ClientListMethod>(NoParams {}).await.unwrap();
    let id = clients
        .clients
        .iter()
        .find(|x| x.name.as_str() == "Phone")
        .unwrap()
        .id
        .clone();
    c.call::<ClientRevoke>(ClientRef { client_id: id }).await.unwrap();
    for _ in 0..200 {
        if phone.is_closed() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(phone.is_closed());
    assert!(matches!(
        phone.call::<RuntimeInfoMethod>(NoParams {}).await,
        Err(ClientError::Closed)
    ));
    assert!(matches!(
        openchums_client_sdk::Client::connect(&l.url(), &token).await,
        Err(ClientError::Connect(_))
    ));
    c.close().await;
    l.stop().await;
}
