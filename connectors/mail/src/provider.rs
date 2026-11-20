use crate::mime;
use base64::{
    Engine,
    engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD},
};
use reqwest::{Client, Url};
use serde_json::{Value, json};
use std::time::Duration;

const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug)]
pub enum Failure {
    Refused(&'static str),
    Uncertain,
}

pub struct Gmail {
    client: Client,
    base: Url,
    token: String,
}

impl Gmail {
    pub fn new(base: Url, token: String) -> Result<Self, &'static str> {
        if token.is_empty() {
            return Err("The Gmail token must be configured.");
        }
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| "Could not initialize the Gmail API client.")?;
        Ok(Self { client, base, token })
    }

    fn url(&self, parts: &[&str]) -> Url {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .expect("hierarchical provider URL")
            .pop_if_empty()
            .extend(parts);
        url
    }

    async fn request(&self, url: Url, payload: Option<Value>) -> Result<Value, Failure> {
        let write = payload.is_some();
        let incomplete = || {
            if write {
                Failure::Uncertain
            } else {
                Failure::Refused("Could not read from Gmail.")
            }
        };
        let request = match payload {
            Some(body) => self.client.post(url).json(&body),
            None => self.client.get(url),
        };
        let mut response = request
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(|_| incomplete())?;
        if !response.status().is_success() {
            return Err(match (write, response.status().as_u16()) {
                (true, 400 | 401 | 403 | 404) | (false, _) => Failure::Refused("Gmail rejected the request."),
                _ => Failure::Uncertain,
            });
        }
        let mut body = Vec::new();
        while let Some(part) = response.chunk().await.map_err(|_| incomplete())? {
            if body.len() + part.len() > MAX_BYTES {
                return Err(incomplete());
            }
            body.extend_from_slice(&part);
        }
        serde_json::from_slice(&body).map_err(|_| incomplete())
    }

    pub async fn new_mail(&self) -> Result<Value, Failure> {
        let mut url = self.url(&["messages"]);
        url.query_pairs_mut()
            .append_pair("labelIds", "INBOX")
            .append_pair("labelIds", "UNREAD")
            .append_pair("maxResults", "8");
        let listing = self.request(url, None).await?;
        let mut summaries = Vec::new();
        if let Some(messages) = listing["messages"].as_array() {
            for message in messages.iter().take(8) {
                let id = message["id"]
                    .as_str()
                    .ok_or(Failure::Refused("Gmail returned an invalid message ID."))?;
                summaries.push(self.message(id, false).await?);
            }
        }
        Ok(json!({"messages": summaries, "more": listing["nextPageToken"].is_string()}))
    }

    pub async fn message(&self, id: &str, full: bool) -> Result<Value, Failure> {
        if !mime::valid_id(id) {
            return Err(Failure::Refused(
                "Use a Gmail message ID returned by the connector.",
            ));
        }
        let mut url = self.url(&["messages", id]);
        url.query_pairs_mut()
            .append_pair("format", if full { "full" } else { "metadata" });
        let raw = self.request(url, None).await?;
        if raw["id"] != id {
            return Err(Failure::Refused("Gmail did not return the requested message."));
        }
        let mut output = json!({
            "messageId": raw["id"],
            "from": header(&raw, "From"),
            "subject": header(&raw, "Subject"),
            "date": header(&raw, "Date"),
            "snippet": raw["snippet"]
        });
        if full {
            output["text"] = json!(plain_text(&raw["payload"]));
        }
        Ok(output)
    }

    async fn draft_bytes(&self, id: &str) -> Result<Vec<u8>, Failure> {
        let mut url = self.url(&["drafts", id]);
        url.query_pairs_mut().append_pair("format", "raw");
        let draft = self.request(url, None).await?;
        if draft["id"] != id {
            return Err(Failure::Refused("Gmail did not return the requested draft."));
        }
        draft["message"]["raw"]
            .as_str()
            .and_then(decode_url)
            .ok_or(Failure::Refused("Gmail did not return valid draft content."))
    }

    pub async fn create_draft(&self, to: &str, subject: &str, body: &str) -> Result<Value, Failure> {
        let profile = self.request(self.url(&["profile"]), None).await?;
        let sender = profile["emailAddress"]
            .as_str()
            .ok_or(Failure::Refused("Gmail did not return a sender address."))?;
        let raw = mime::draft(sender, to, subject, body).map_err(Failure::Refused)?;
        let created = self
            .request(self.url(&["drafts"]), Some(json!({"message": {"raw": raw}})))
            .await?;
        let id = created["id"]
            .as_str()
            .filter(|id| mime::valid_id(id))
            .ok_or(Failure::Uncertain)?;
        let bytes = self.draft_bytes(id).await.map_err(|_| Failure::Uncertain)?;
        Ok(json!({"draftId": format!("{id}.{}", mime::fingerprint(&bytes))}))
    }

    pub async fn send(&self, handle: &str, to: &str, key: &str) -> Result<Value, Failure> {
        let id_header = mime::message_id(key).map_err(Failure::Refused)?;
        let (id, fingerprint) = mime::read_handle(handle).map_err(Failure::Refused)?;
        let bytes = self.draft_bytes(id).await?;
        if mime::fingerprint(&bytes) != fingerprint {
            return Err(Failure::Refused(
                "The Gmail draft changed. Create and approve a new draft.",
            ));
        }
        let raw = mime::stamp(&bytes, to, &id_header).map_err(Failure::Refused)?;
        // Send the approved snapshot in the request body so a concurrent Gmail edit cannot replace it.
        let sent = self
            .request(
                self.url(&["drafts", "send"]),
                Some(json!({"id": id, "message": {"raw": raw}})),
            )
            .await?;
        let message = sent["id"]
            .as_str()
            .filter(|id| mime::valid_id(id))
            .ok_or(Failure::Uncertain)?;
        Ok(json!({"messageId": message, "status": "sent"}))
    }

    pub async fn reconciled(&self, key: &str) -> Result<bool, Failure> {
        let id_header = mime::message_id(key).map_err(Failure::Refused)?;
        let mut url = self.url(&["messages"]);
        url.query_pairs_mut()
            .append_pair("labelIds", "SENT")
            .append_pair("q", &format!("rfc822msgid:{id_header}"))
            .append_pair("maxResults", "2");
        let listing = self.request(url, None).await?;
        let Some(messages) = listing["messages"].as_array() else {
            return Ok(false);
        };
        let [message] = messages.as_slice() else {
            return Ok(false);
        };
        if listing["nextPageToken"].is_string() {
            return Ok(false);
        }
        let Some(id) = message["id"].as_str().filter(|id| mime::valid_id(id)) else {
            return Ok(false);
        };
        let mut url = self.url(&["messages", id]);
        url.query_pairs_mut()
            .append_pair("format", "metadata")
            .append_pair("metadataHeaders", "Message-ID");
        let found = self.request(url, None).await?;
        let in_sent = found["labelIds"]
            .as_array()
            .is_some_and(|labels| labels.iter().any(|label| label == "SENT"));
        Ok(found["id"] == id && in_sent && header(&found, "Message-ID") == Some(id_header.as_str()))
    }
}

fn header<'a>(message: &'a Value, name: &str) -> Option<&'a str> {
    message["payload"]["headers"].as_array()?.iter().find(|entry| {
        entry["name"]
            .as_str()
            .is_some_and(|label| label.eq_ignore_ascii_case(name))
    })?["value"]
        .as_str()
}

fn decode_url(data: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD
        .decode(data)
        .or_else(|_| URL_SAFE.decode(data))
        .ok()
}

fn plain_text(part: &Value) -> Option<String> {
    if part["mimeType"] == "text/plain" && part["filename"].as_str().unwrap_or("").is_empty() {
        let bytes = decode_url(part["body"]["data"].as_str()?)?;
        let text = String::from_utf8(bytes).ok()?;
        return Some(text.chars().take(16000).collect());
    }
    part["parts"].as_array()?.iter().find_map(plain_text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        extract::{Query, State},
        http::{HeaderMap, StatusCode},
        response::{IntoResponse, Response},
        routing::{get, post},
    };
    use std::{
        collections::BTreeMap,
        sync::{Arc, Mutex},
    };

    const MESSAGE_ID: &str = "<openchums-act_000001@openchums.invalid>";

    #[derive(Default)]
    struct Mailbox {
        draft: Option<String>,
        sent: Option<String>,
        send_calls: usize,
    }
    type Shared = Arc<Mutex<Mailbox>>;

    fn checked_auth(headers: &HeaderMap) {
        assert_eq!(headers["authorization"], "Bearer fixture-token");
    }

    async fn create(State(state): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> Json<Value> {
        checked_auth(&headers);
        state.lock().unwrap().draft = Some(body["message"]["raw"].as_str().unwrap().into());
        Json(serde_json::from_str(include_str!("../fixtures/draft-created.json")).unwrap())
    }

    async fn get_draft(
        State(state): State<Shared>,
        Query(query): Query<BTreeMap<String, String>>,
        headers: HeaderMap,
    ) -> Json<Value> {
        checked_auth(&headers);
        assert_eq!(query["format"], "raw");
        Json(json!({"id": "r-fixture", "message": {"raw": state.lock().unwrap().draft}}))
    }

    async fn send(State(state): State<Shared>, headers: HeaderMap, Json(body): Json<Value>) -> Response {
        checked_auth(&headers);
        assert_eq!(body["id"], "r-fixture");
        let raw = decode_url(body["message"]["raw"].as_str().unwrap()).unwrap();
        let mut state = state.lock().unwrap();
        state.sent = Some(String::from_utf8(raw).unwrap());
        state.send_calls += 1;
        // The provider performed the work, but the approval caller observes an ambiguous response.
        StatusCode::SERVICE_UNAVAILABLE.into_response()
    }

    async fn sent_list(
        State(state): State<Shared>,
        Query(query): Query<BTreeMap<String, String>>,
        headers: HeaderMap,
    ) -> Json<Value> {
        checked_auth(&headers);
        assert_eq!(query["labelIds"], "SENT");
        assert_eq!(query["q"], format!("rfc822msgid:{MESSAGE_ID}"));
        let sent = state
            .lock()
            .unwrap()
            .sent
            .as_ref()
            .is_some_and(|raw| raw.starts_with(&format!("Message-ID: {MESSAGE_ID}\r\n")));
        Json(if sent {
            serde_json::from_str(include_str!("../fixtures/sent-list.json")).unwrap()
        } else {
            json!({"resultSizeEstimate": 0})
        })
    }

    async fn message(Query(query): Query<BTreeMap<String, String>>, headers: HeaderMap) -> Json<Value> {
        checked_auth(&headers);
        if query["format"] == "full" {
            return Json(json!({
                "id": "m-sent-fixture",
                "snippet": "Stock report",
                "payload": {
                    "mimeType": "text/plain",
                    "headers": [{"name": "Subject", "value": "Report"}],
                    "body": {"data": URL_SAFE_NO_PAD.encode("Stock report")}
                }
            }));
        }
        assert_eq!(query["format"], "metadata");
        assert_eq!(query["metadataHeaders"], "Message-ID");
        Json(serde_json::from_str(include_str!("../fixtures/sent-message.json")).unwrap())
    }

    #[tokio::test]
    async fn s_125_inv_08_a_lost_send_is_found_by_header_and_never_resent() {
        let mailbox: Shared = Arc::default();
        let app = Router::new()
            .route(
                "/gmail/v1/users/me/profile",
                get(|headers: HeaderMap| async move {
                    checked_auth(&headers);
                    Json(json!({"emailAddress": "sender@example.test"}))
                }),
            )
            .route("/gmail/v1/users/me/drafts", post(create))
            .route("/gmail/v1/users/me/drafts/r-fixture", get(get_draft))
            .route("/gmail/v1/users/me/drafts/send", post(send))
            .route("/gmail/v1/users/me/messages", get(sent_list))
            .route("/gmail/v1/users/me/messages/m-sent-fixture", get(message))
            .with_state(mailbox.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = Url::parse(&format!(
            "http://{}/gmail/v1/users/me/",
            listener.local_addr().unwrap()
        ))
        .unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let gmail = Gmail::new(base, "fixture-token".into()).unwrap();
        let to = "buyer@example.test";
        let key = "openchums-act_000001";
        assert!(!gmail.reconciled(key).await.unwrap());
        let draft = gmail.create_draft(to, "Report", "Stock report").await.unwrap();
        let handle = draft["draftId"].as_str().unwrap();
        let original = mailbox.lock().unwrap().draft.clone();
        mailbox.lock().unwrap().draft = Some(URL_SAFE_NO_PAD.encode(b"Edited draft"));
        assert!(matches!(
            gmail.send(handle, to, key).await,
            Err(Failure::Refused(_))
        ));
        mailbox.lock().unwrap().draft = original;
        assert!(matches!(
            gmail.send(handle, "wrong@example.test", key).await,
            Err(Failure::Refused(_))
        ));
        assert_eq!(mailbox.lock().unwrap().send_calls, 0);
        assert!(matches!(
            gmail.send(handle, to, key).await,
            Err(Failure::Uncertain)
        ));
        assert!(gmail.reconciled(key).await.unwrap());
        let read = gmail.message("m-sent-fixture", true).await.unwrap();
        assert_eq!(read["subject"], "Report");
        assert_eq!(read["text"], "Stock report");
        assert_eq!(mailbox.lock().unwrap().send_calls, 1);
        server.abort();
    }
}
