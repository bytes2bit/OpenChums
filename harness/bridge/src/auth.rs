//! The bridge's ChatGPT session (SPEC §4.7, ADR-0041): which endpoints it uses, the tokens the
//! runtime gave it or sign-in produced, refresh before expiry or after a 401, and the model catalog.
//! Refreshed tokens go back to the runtime on the request that caused the refresh.
use crate::Out;
use codex_api::{
    login::{self, LoginClient, LoginError, Tokens},
    models::{CatalogError, ModelsClient},
    responses_client::{ResponsesClient, ResponsesError},
};
use openchums_protocol::*;
use std::sync::{Arc, Mutex};

/// Refresh this long before the access token expires.
const REFRESH_MARGIN_SECONDS: u64 = 300;

pub(crate) enum Endpoints {
    /// The pinned subscription endpoints over HTTPS.
    Production,
    /// A test client that is always signed in and has no catalog.
    Fixed(Arc<ResponsesClient>),
    /// A synthetic loopback server for the Responses, models and sign-in paths.
    #[cfg(any(test, feature = "synthetic"))]
    Loopback(std::net::SocketAddr),
}

/// Where a refresh is reported: the request being served.
pub(crate) struct Replies<'a> {
    pub tx: &'a Out,
    pub request_id: PositiveInt,
}

impl Replies<'_> {
    pub async fn send(&self, body: BridgeReply) {
        let frame = BridgeFrame {
            version: BridgeVersion,
            request_id: self.request_id,
            body,
        };
        let _ = self.tx.send(frame).await;
    }
}

pub(crate) struct Auth {
    endpoints: Endpoints,
    tokens: Mutex<Option<Tokens>>,
    models: Mutex<Vec<ConfiguredModel>>,
    /// Serialises refreshes: refresh tokens rotate, so two at once would spend one twice.
    refreshing: tokio::sync::Mutex<()>,
    /// The issuer refused the refresh token: signed out until the user signs in again.
    expired: std::sync::atomic::AtomicBool,
    /// Refresh the credentials once before their first use, whatever their expiry
    /// (`--refresh-first`, used by the live check to prove refresh on a real account).
    refresh_first: std::sync::atomic::AtomicBool,
}

pub(crate) fn credentials(t: &Tokens) -> Option<EngineCredentials> {
    Some(EngineCredentials {
        id_token: Secret::new(t.id_token.clone()).ok()?,
        access_token: Secret::new(t.access_token.clone()).ok()?,
        refresh_token: Secret::new(t.refresh_token.clone()).ok()?,
        account_id: NonEmpty::new(t.account_id.clone()).ok()?,
    })
}

fn tokens(c: &EngineCredentials) -> Tokens {
    Tokens {
        id_token: c.id_token.expose().into(),
        access_token: c.access_token.expose().into(),
        refresh_token: c.refresh_token.expose().into(),
        account_id: c.account_id.to_string(),
    }
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Auth {
    pub fn new(endpoints: Endpoints, tokens: Option<Tokens>) -> Self {
        Self {
            endpoints,
            tokens: Mutex::new(tokens),
            models: Mutex::new(Vec::new()),
            refreshing: tokio::sync::Mutex::new(()),
            expired: std::sync::atomic::AtomicBool::new(false),
            refresh_first: std::sync::atomic::AtomicBool::new(false),
        }
    }

    pub fn refresh_first(&self) {
        self.refresh_first
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    fn signed_out_state(&self) -> AuthState {
        if self.expired.load(std::sync::atomic::Ordering::SeqCst) {
            AuthState::Expired
        } else {
            AuthState::SignedOut
        }
    }

    pub fn signed_in(&self) -> bool {
        matches!(self.endpoints, Endpoints::Fixed(_)) || self.tokens.lock().expect("tokens").is_some()
    }

    pub fn configure(&self, models: Vec<ConfiguredModel>) {
        *self.models.lock().expect("models") = models;
    }

    pub fn authenticate(&self, credentials: &EngineCredentials) -> Result<(), &'static str> {
        let t = tokens(credentials);
        // The ID token must name the account the credentials claim (INV-18: no silent switch).
        if login::account_id(&t.id_token).as_deref() != Some(t.account_id.as_str()) {
            return Err("The credentials name a different account than their ID token.");
        }
        self.set_tokens(t);
        Ok(())
    }

    pub fn sign_out(&self) -> Option<Tokens> {
        self.tokens.lock().expect("tokens").take()
    }

    pub fn login(&self) -> Result<LoginClient, LoginError> {
        match &self.endpoints {
            #[cfg(any(test, feature = "synthetic"))]
            Endpoints::Loopback(addr) => LoginClient::loopback(*addr),
            _ => LoginClient::new(),
        }
    }

    pub fn set_tokens(&self, t: Tokens) {
        self.expired.store(false, std::sync::atomic::Ordering::SeqCst);
        *self.tokens.lock().expect("tokens") = Some(t);
    }

    fn current(&self) -> Option<Tokens> {
        self.tokens.lock().expect("tokens").clone()
    }

    /// Refreshes the tokens now, or reports why it cannot. A refused refresh signs the bridge out:
    /// the user must sign in again.
    pub async fn refresh(&self, replies: &Replies<'_>, stale: &Tokens) -> Result<(), LoginError> {
        let _one = self.refreshing.lock().await;
        let Some(current) = self.current() else {
            return Err(LoginError::SignInAgain);
        };
        if current.access_token != stale.access_token {
            // Another request refreshed while this one waited.
            return Ok(());
        }
        match self.login()?.refresh(&current).await {
            Ok(fresh) => {
                let sent = credentials(&fresh);
                self.set_tokens(fresh);
                if let Some(credentials) = sent {
                    replies
                        .send(BridgeReply::CredentialsRefreshed { credentials })
                        .await;
                }
                Ok(())
            }
            Err(LoginError::SignInAgain) => {
                self.sign_out();
                self.expired.store(true, std::sync::atomic::Ordering::SeqCst);
                Err(LoginError::SignInAgain)
            }
            Err(e) => Err(e),
        }
    }

    /// Tokens valid for a while longer, refreshed first if they are about to expire.
    async fn fresh(&self, replies: &Replies<'_>) -> Option<Tokens> {
        let t = self.current()?;
        let first = self
            .refresh_first
            .swap(false, std::sync::atomic::Ordering::SeqCst);
        if first
            || login::expires_at(&t.access_token)
                .is_some_and(|exp| exp <= now_seconds() + REFRESH_MARGIN_SECONDS)
        {
            self.refresh(replies, &t).await.ok()?;
            return self.current();
        }
        Some(t)
    }

    /// A Responses client for the current account, with the tokens it was built from.
    pub async fn responses(
        &self,
        replies: &Replies<'_>,
    ) -> Result<(Arc<ResponsesClient>, Option<Tokens>), ResponsesError> {
        if let Endpoints::Fixed(client) = &self.endpoints {
            return Ok((client.clone(), None));
        }
        let t = self.fresh(replies).await.ok_or(ResponsesError::AuthRequired)?;
        let client = match &self.endpoints {
            #[cfg(any(test, feature = "synthetic"))]
            Endpoints::Loopback(addr) => ResponsesClient::loopback(*addr, &t.access_token, &t.account_id)?,
            _ => ResponsesClient::new(&t.access_token, &t.account_id)?,
        };
        Ok((Arc::new(client), Some(t)))
    }

    /// The sign-in state, the configured models the account's catalog lists with the efforts it
    /// reports, and how the catalog read ended. Astra is never listed (INV-18).
    pub async fn catalog(
        &self,
        replies: &Replies<'_>,
    ) -> (AuthState, Vec<AvailableModel>, Option<ModelDiscovery>) {
        if matches!(self.endpoints, Endpoints::Fixed(_)) {
            return (AuthState::SignedIn, Vec::new(), None);
        }
        let not_read = |outcome, status: Option<u16>| {
            Some(ModelDiscovery {
                outcome,
                http_status: status.and_then(|s| PositiveInt::new(u64::from(s)).ok()),
                catalog: Vec::new(),
            })
        };
        let mut retried = false;
        loop {
            let Some(t) = self.fresh(replies).await else {
                return (
                    self.signed_out_state(),
                    Vec::new(),
                    not_read(DiscoveryOutcome::NotAttempted, None),
                );
            };
            let client = match &self.endpoints {
                #[cfg(any(test, feature = "synthetic"))]
                Endpoints::Loopback(addr) => ModelsClient::loopback(*addr, &t.access_token, &t.account_id),
                _ => ModelsClient::new(&t.access_token, &t.account_id),
            };
            let listed = match client {
                Ok(c) => c.list_models().await,
                Err(e) => Err(e),
            };
            // The catalog could not be read now: no model is claimed available, and the outcome
            // says why (ADR-0044).
            let (outcome, status) = match listed {
                Ok(catalog) => {
                    return (
                        AuthState::SignedIn,
                        self.available(&catalog),
                        Some(discovered(&catalog)),
                    );
                }
                Err(CatalogError::AuthRequired) if !retried => {
                    retried = true;
                    if self.refresh(replies, &t).await.is_err() {
                        return (
                            self.after_refresh_failure(),
                            Vec::new(),
                            not_read(DiscoveryOutcome::AuthRequired, Some(401)),
                        );
                    }
                    continue;
                }
                Err(CatalogError::AuthRequired) => {
                    return (
                        AuthState::Expired,
                        Vec::new(),
                        not_read(DiscoveryOutcome::AuthRequired, Some(401)),
                    );
                }
                Err(CatalogError::AccessDenied) => (DiscoveryOutcome::AccessDenied, Some(403)),
                Err(CatalogError::SubscriptionLimited { .. }) => {
                    (DiscoveryOutcome::SubscriptionLimited, Some(429))
                }
                Err(CatalogError::Rejected { status }) => (DiscoveryOutcome::Rejected, Some(status)),
                Err(CatalogError::Unavailable) => (DiscoveryOutcome::Unavailable, None),
                Err(CatalogError::InvalidCatalog) => (DiscoveryOutcome::InvalidCatalog, None),
            };
            return (AuthState::SignedIn, Vec::new(), not_read(outcome, status));
        }
    }

    fn after_refresh_failure(&self) -> AuthState {
        if self.signed_in() {
            AuthState::Expired
        } else {
            self.signed_out_state()
        }
    }

    fn available(&self, catalog: &[codex_api::models::ModelInfo]) -> Vec<AvailableModel> {
        let configured = self.models.lock().expect("models").clone();
        configured
            .into_iter()
            .filter(|c| !c.model_id.as_str().to_ascii_lowercase().contains("astra"))
            .filter_map(|c| {
                let info = catalog.iter().find(|m| m.slug == c.model_id.as_str())?;
                let efforts: Vec<Effort> = info
                    .supported_reasoning_levels
                    .iter()
                    .filter_map(|e| Effort::new(e.effort.clone()).ok())
                    .collect();
                let default_effort = info
                    .default_reasoning_level
                    .as_ref()
                    .and_then(|e| Effort::new(e.clone()).ok())
                    .or_else(|| efforts.first().cloned())?;
                Some(AvailableModel {
                    family: c.family,
                    model_id: c.model_id,
                    efforts,
                    default_effort,
                })
            })
            .collect()
    }
}

/// The catalog's own model IDs, so a configured ID it lacks can be compared with what the
/// account lists. Astra is never reported (INV-18).
fn discovered(catalog: &[codex_api::models::ModelInfo]) -> ModelDiscovery {
    ModelDiscovery {
        outcome: DiscoveryOutcome::Listed,
        http_status: None,
        catalog: catalog
            .iter()
            .filter(|m| !m.slug.to_ascii_lowercase().contains("astra"))
            .filter_map(|m| NonEmpty::new(m.slug.clone()).ok())
            .take(MAX_DISCOVERY_CATALOG)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use crate::{Harness, serve};
    use base64::Engine as _;
    use openchums_protocol::*;
    use serde_json::{Value, json};
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
        net::TcpListener,
    };

    fn jwt(claims: Value) -> String {
        let enc = |v: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v);
        format!("{}.{}.sig", enc(b"{}"), enc(claims.to_string().as_bytes()))
    }
    fn id_token(account: &str) -> String {
        jwt(json!({"https://api.openai.com/auth": {"chatgpt_account_id": account}}))
    }
    fn access(exp_in: i64) -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        jwt(json!({"exp": now + exp_in}))
    }

    type Script = HashMap<&'static str, Vec<(&'static str, String)>>;

    /// A synthetic issuer and catalog: each path answers from its own queue, in order, and every
    /// request is recorded as (path, body).
    async fn server(script: Script) -> (std::net::SocketAddr, Arc<Mutex<Vec<(String, String)>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let script = Arc::new(Mutex::new(script));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let (script, log) = (script.clone(), log.clone());
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") {
                        let Ok(b) = s.read_u8().await else { return };
                        head.push(b);
                    }
                    let head = String::from_utf8(head).unwrap();
                    let path = head
                        .split(' ')
                        .nth(1)
                        .unwrap()
                        .split('?')
                        .next()
                        .unwrap()
                        .to_owned();
                    let n: usize = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .map(|v| v.trim().parse().unwrap())
                        })
                        .unwrap_or(0);
                    let mut body = vec![0; n];
                    s.read_exact(&mut body).await.unwrap();
                    log.lock()
                        .unwrap()
                        .push((path.clone(), String::from_utf8(body).unwrap()));
                    let (status, reply) = script
                        .lock()
                        .unwrap()
                        .get_mut(path.as_str())
                        .and_then(|q| (!q.is_empty()).then(|| q.remove(0)))
                        .unwrap_or(("404 Not Found", "{}".into()));
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    );
                    let _ = s.write_all(resp.as_bytes()).await;
                });
            }
        });
        (addr, seen)
    }

    struct Daemon(DuplexStream, DuplexStream);
    impl Daemon {
        async fn send(&mut self, id: u64, body: Value) {
            let frame = json!({"version":1,"requestId":id,"body":body}).to_string();
            self.0
                .write_all(&(frame.len() as u32).to_be_bytes())
                .await
                .unwrap();
            self.0.write_all(frame.as_bytes()).await.unwrap();
        }
        async fn next(&mut self) -> BridgeFrame<BridgeReply> {
            let mut header = [0; 4];
            tokio::time::timeout(Duration::from_secs(10), self.1.read_exact(&mut header))
                .await
                .unwrap()
                .unwrap();
            let mut body = vec![0; bridge_body_length(header).unwrap()];
            self.1.read_exact(&mut body).await.unwrap();
            BridgeFrame::decode(header, &body).unwrap()
        }
        async fn capabilities(&mut self, id: u64) -> (Vec<EngineCredentials>, EngineCapabilities) {
            self.send(id, json!({"op":"capabilities"})).await;
            let mut refreshed = Vec::new();
            loop {
                let frame = self.next().await;
                assert_eq!(frame.request_id.get(), id);
                match frame.body {
                    BridgeReply::CredentialsRefreshed { credentials } => refreshed.push(credentials),
                    BridgeReply::Capabilities { capabilities } => return (refreshed, capabilities),
                    other => panic!("{other:?}"),
                }
            }
        }
    }

    fn bridge(addr: std::net::SocketAddr) -> Daemon {
        let (daemon_in, bridge_in) = tokio::io::duplex(1 << 16);
        let (bridge_out, daemon_out) = tokio::io::duplex(1 << 16);
        tokio::spawn(serve(
            bridge_in,
            bridge_out,
            Harness::loopback(addr, false).without_workers(),
        ));
        Daemon(daemon_in, daemon_out)
    }

    fn catalog() -> String {
        json!({"models":[
            {"slug":"fixture-luna","default_reasoning_level":"medium","supported_reasoning_levels":[{"effort":"low"},{"effort":"medium"},{"effort":"high"},{"effort":"xhigh"}]},
            {"slug":"fixture-astra","supported_reasoning_levels":[{"effort":"high"}]}
        ]})
        .to_string()
    }

    fn configure() -> Value {
        json!({"op":"configure","models":[
            {"family":"luna","modelId":"fixture-luna"},
            {"family":"terra","modelId":"fixture-terra"},
            {"family":"sol","modelId":"fixture-astra"}
        ]})
    }

    fn credentials(access_token: &str, account: &str) -> Value {
        json!({"idToken": id_token(account), "accessToken": access_token, "refreshToken": "synthetic-refresh-1", "accountId": "acct-1"})
    }

    #[tokio::test]
    async fn e6_sign_in_reports_the_code_then_the_credentials_and_discovery_lists_configured_models() {
        let tokens = json!({"id_token": id_token("acct-1"), "access_token": access(3600), "refresh_token": "synthetic-refresh-1"});
        let (addr, _) = server(Script::from([
            (
                "/api/accounts/deviceauth/usercode",
                vec![(
                    "200 OK",
                    r#"{"device_auth_id":"d","user_code":"WXYZ-0001","interval":"1"}"#.into(),
                )],
            ),
            (
                "/api/accounts/deviceauth/token",
                vec![(
                    "200 OK",
                    r#"{"authorization_code":"c","code_challenge":"x","code_verifier":"v"}"#.into(),
                )],
            ),
            ("/oauth/token", vec![("200 OK", tokens.to_string())]),
            ("/models", vec![("200 OK", catalog())]),
        ]))
        .await;
        let mut d = bridge(addr);
        let (_, caps) = d.capabilities(1).await;
        assert_eq!((caps.auth.state, caps.models.len()), (AuthState::SignedOut, 0));
        assert_eq!(caps.discovery.unwrap().outcome, DiscoveryOutcome::NotAttempted);
        d.send(2, configure()).await;
        assert!(matches!(d.next().await.body, BridgeReply::Ack {}));
        d.send(3, json!({"op":"sign_in"})).await;
        let BridgeReply::SignInStarted { sign_in } = d.next().await.body else {
            panic!()
        };
        assert_eq!(sign_in.user_code.as_str(), "WXYZ-0001");
        assert_eq!(
            sign_in.verification_url.to_string(),
            format!("http://{addr}/codex/device")
        );
        let done = d.next().await;
        assert_eq!(done.request_id.get(), 3);
        let BridgeReply::SignedIn { credentials } = done.body else {
            panic!("{:?}", done.body)
        };
        assert_eq!(credentials.account_id.as_str(), "acct-1");
        let (_, caps) = d.capabilities(4).await;
        assert_eq!(caps.auth.state, AuthState::SignedIn);
        // Only configured models the catalog lists; Astra never, whatever is configured.
        assert_eq!(caps.models.len(), 1, "{:?}", caps.models);
        let luna = &caps.models[0];
        assert_eq!(
            (luna.family, luna.model_id.as_str()),
            (ModelFamily::Luna, "fixture-luna")
        );
        let efforts: Vec<&str> = luna.efforts.iter().map(|e| e.as_str()).collect();
        assert_eq!(
            efforts,
            ["low", "medium", "high", "xhigh"],
            "discovery reports the provider's actual efforts"
        );
        // The catalog's own IDs are reported beside the configured ones, never Astra.
        let discovery = caps.discovery.unwrap();
        assert_eq!(discovery.outcome, DiscoveryOutcome::Listed);
        let listed: Vec<&str> = discovery.catalog.iter().map(NonEmpty::as_str).collect();
        assert_eq!(listed, ["fixture-luna"]);
    }

    #[tokio::test]
    async fn sc_31_a_catalog_that_cannot_be_read_says_why_and_claims_no_model() {
        let (addr, _) = server(Script::from([(
            "/models",
            vec![
                ("400 Bad Request", "{}".into()),
                ("503 Service Unavailable", "{}".into()),
                ("200 OK", "not json".into()),
                ("403 Forbidden", "{}".into()),
            ],
        )]))
        .await;
        let mut d = bridge(addr);
        d.send(
            1,
            json!({"op":"authenticate","credentials":credentials(&access(3600), "acct-1")}),
        )
        .await;
        d.next().await;
        d.send(2, configure()).await;
        d.next().await;
        for (n, (outcome, status)) in [
            (DiscoveryOutcome::Rejected, Some(400)),
            (DiscoveryOutcome::Unavailable, None),
            (DiscoveryOutcome::InvalidCatalog, None),
            (DiscoveryOutcome::AccessDenied, Some(403)),
        ]
        .into_iter()
        .enumerate()
        {
            let (_, caps) = d.capabilities(3 + n as u64).await;
            assert_eq!((caps.auth.state, caps.models.len()), (AuthState::SignedIn, 0));
            let discovery = caps.discovery.unwrap();
            assert_eq!(
                (discovery.outcome, discovery.http_status.map(|s| s.get())),
                (outcome, status)
            );
            assert!(discovery.catalog.is_empty());
        }
    }

    #[tokio::test]
    async fn inv_05_an_expiring_token_is_refreshed_and_handed_back_on_the_same_request() {
        let rotated = |n: u32| {
            json!({"access_token": access(3600), "refresh_token": format!("synthetic-refresh-{n}")})
                .to_string()
        };
        let (addr, seen) = server(Script::from([
            (
                "/oauth/token",
                vec![("200 OK", rotated(2)), ("200 OK", rotated(3))],
            ),
            (
                "/models",
                vec![("401 Unauthorized", "{}".into()), ("200 OK", catalog())],
            ),
        ]))
        .await;
        let mut d = bridge(addr);
        d.send(
            1,
            json!({"op":"authenticate","credentials":credentials(&access(60), "acct-1")}),
        )
        .await;
        assert!(matches!(d.next().await.body, BridgeReply::Ack {}));
        d.send(2, configure()).await;
        d.next().await;
        // The token expires within the margin, so it is refreshed before the catalog is read; the
        // catalog then answers 401 once, so it is refreshed again and the read repeated.
        let (refreshed, caps) = d.capabilities(3).await;
        let rotated: Vec<&str> = refreshed.iter().map(|c| c.refresh_token.expose()).collect();
        assert_eq!(rotated, ["synthetic-refresh-2", "synthetic-refresh-3"]);
        assert_eq!((caps.auth.state, caps.models.len()), (AuthState::SignedIn, 1));
        let seen = seen.lock().unwrap().clone();
        let spent: Vec<String> = seen
            .iter()
            .filter(|(p, _)| p == "/oauth/token")
            .map(|(_, b)| {
                serde_json::from_str::<Value>(b).unwrap()["refresh_token"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            spent,
            ["synthetic-refresh-1", "synthetic-refresh-2"],
            "each refresh spends the newest token"
        );
    }

    #[tokio::test]
    async fn refresh_first_refreshes_long_lived_credentials_once_before_first_use() {
        let (addr, seen) = server(Script::from([
            (
                "/oauth/token",
                vec![(
                    "200 OK",
                    json!({"access_token": access(3600), "refresh_token": "synthetic-refresh-2"}).to_string(),
                )],
            ),
            ("/models", vec![("200 OK", catalog()), ("200 OK", catalog())]),
        ]))
        .await;
        let (daemon_in, bridge_in) = tokio::io::duplex(1 << 16);
        let (bridge_out, daemon_out) = tokio::io::duplex(1 << 16);
        tokio::spawn(serve(
            bridge_in,
            bridge_out,
            Harness::loopback(addr, false).without_workers().refresh_first(),
        ));
        let mut d = Daemon(daemon_in, daemon_out);
        d.send(
            1,
            json!({"op":"authenticate","credentials":credentials(&access(3600), "acct-1")}),
        )
        .await;
        assert!(matches!(d.next().await.body, BridgeReply::Ack {}));
        // An hour from expiry, outside the margin: only `--refresh-first` makes this refresh.
        let (refreshed, caps) = d.capabilities(2).await;
        let rotated: Vec<&str> = refreshed.iter().map(|c| c.refresh_token.expose()).collect();
        assert_eq!(rotated, ["synthetic-refresh-2"]);
        assert_eq!(caps.auth.state, AuthState::SignedIn);
        let (refreshed, _) = d.capabilities(3).await;
        assert!(refreshed.is_empty(), "only once");
        let refreshes = seen
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p == "/oauth/token")
            .count();
        assert_eq!(refreshes, 1);
    }

    #[tokio::test]
    async fn sc_31_a_refused_refresh_signs_the_bridge_out_and_a_foreign_account_is_refused() {
        let (addr, seen) = server(Script::from([(
            "/oauth/token",
            vec![("400 Bad Request", r#"{"error":"invalid_grant"}"#.into())],
        )]))
        .await;
        let mut d = bridge(addr);
        d.send(
            1,
            json!({"op":"authenticate","credentials":credentials("synthetic-access", "acct-2")}),
        )
        .await;
        assert!(
            matches!(d.next().await.body, BridgeReply::Error { error } if error.code() == ErrorCode::InvalidArgument)
        );
        d.send(
            2,
            json!({"op":"authenticate","credentials":credentials(&access(10), "acct-1")}),
        )
        .await;
        assert!(matches!(d.next().await.body, BridgeReply::Ack {}));
        let (refreshed, caps) = d.capabilities(3).await;
        assert!(refreshed.is_empty());
        assert_eq!(caps.auth.state, AuthState::Expired);
        // The dead token is forgotten: nothing is sent to the issuer again.
        let (_, caps) = d.capabilities(4).await;
        assert_eq!(caps.auth.state, AuthState::Expired);
        assert_eq!(
            seen.lock()
                .unwrap()
                .iter()
                .filter(|(p, _)| p == "/oauth/token")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn sign_out_revokes_and_forgets() {
        let (addr, seen) = server(Script::from([("/oauth/revoke", vec![("200 OK", "{}".into())])])).await;
        let mut d = bridge(addr);
        d.send(
            1,
            json!({"op":"authenticate","credentials":credentials(&access(3600), "acct-1")}),
        )
        .await;
        d.next().await;
        d.send(2, json!({"op":"sign_out"})).await;
        assert!(matches!(d.next().await.body, BridgeReply::Ack {}));
        let (_, caps) = d.capabilities(3).await;
        assert_eq!(caps.auth.state, AuthState::SignedOut);
        assert_eq!(seen.lock().unwrap()[0].0, "/oauth/revoke");
    }
}
