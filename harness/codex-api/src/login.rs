//! ChatGPT sign-in, refresh and sign-out, extracted from the pinned `login` crate:
//! `device_code_auth.rs` (user code and polling), `server.rs` (`exchange_code_for_tokens`),
//! `oauth/client.rs` (grant parameters), `auth/manager.rs` (`request_chatgpt_token_refresh`,
//! `CLIENT_ID`), `auth/revoke.rs` and `token_data.rs` (account claim).
//!
//! OpenChums changes: one fixed issuer over HTTPS without proxies or redirects; no browser callback
//! server, API-key exchange, workspace forcing, auth.json persistence or client ID override; the
//! caller (the bridge, then the runtime's secret store) keeps the tokens. Failures are content-free:
//! the identity provider may echo credential material in its error bodies.
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::time::Duration;

const ISSUER: &str = "https://auth.openai.com";
const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
/// How long a device code stays valid, as upstream.
pub const DEVICE_CODE_LIFETIME: Duration = Duration::from_secs(15 * 60);
const MAX_AUTH_BODY: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginError {
    /// Device sign-in is not enabled for this account or issuer.
    NotEnabled,
    /// The user did not finish in time.
    Expired,
    /// The refresh token was rejected for good; the user must sign in again.
    SignInAgain,
    /// The account has no ChatGPT workspace the tokens name.
    NoAccount,
    Unavailable,
}

/// What the user must enter, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceCode {
    pub verification_url: String,
    pub user_code: String,
    device_auth_id: String,
    interval: Duration,
}

/// Signed-in tokens. Debug output never shows them.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub id_token: String,
    pub access_token: String,
    pub refresh_token: String,
    pub account_id: String,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokens")
            .field("account_id", &self.account_id)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct UserCodeResponse {
    device_auth_id: String,
    #[serde(alias = "usercode")]
    user_code: String,
    #[serde(default)]
    interval: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct CodeResponse {
    authorization_code: String,
    code_verifier: String,
}

#[derive(Deserialize)]
struct TokenResponse {
    id_token: Option<String>,
    access_token: Option<String>,
    refresh_token: Option<String>,
}

pub struct LoginClient {
    client: reqwest::Client,
    issuer: String,
}

fn transport() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(45))
}

impl LoginClient {
    pub fn new() -> Result<Self, LoginError> {
        Ok(Self {
            client: transport()
                .https_only(true)
                .build()
                .map_err(|_| LoginError::Unavailable)?,
            issuer: ISSUER.into(),
        })
    }

    /// A client for a synthetic loopback issuer. Only test builds can construct one.
    #[cfg(any(test, feature = "loopback"))]
    pub fn loopback(addr: std::net::SocketAddr) -> Result<Self, LoginError> {
        if !addr.ip().is_loopback() {
            return Err(LoginError::Unavailable);
        }
        Ok(Self {
            client: transport().build().map_err(|_| LoginError::Unavailable)?,
            issuer: format!("http://{addr}"),
        })
    }

    async fn post(&self, path: &str, body: Body<'_>) -> Result<(reqwest::StatusCode, Vec<u8>), LoginError> {
        let request = self.client.post(format!("{}{path}", self.issuer));
        let request = match body {
            Body::Json(v) => request.json(&v),
            Body::Form(f) => request.form(f),
        };
        let mut response = request.send().await.map_err(|_| LoginError::Unavailable)?;
        let status = response.status();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| LoginError::Unavailable)? {
            if chunk.len() > MAX_AUTH_BODY - bytes.len() {
                return Err(LoginError::Unavailable);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok((status, bytes))
    }

    /// Step 1: ask for a user code the person enters at the verification URL.
    pub async fn request_device_code(&self) -> Result<DeviceCode, LoginError> {
        let body = serde_json::json!({"client_id": CLIENT_ID});
        let (status, bytes) = self
            .post("/api/accounts/deviceauth/usercode", Body::Json(body))
            .await?;
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(LoginError::NotEnabled);
        }
        if !status.is_success() {
            return Err(LoginError::Unavailable);
        }
        let r: UserCodeResponse = serde_json::from_slice(&bytes).map_err(|_| LoginError::Unavailable)?;
        // Upstream sends the interval as a string; accept a number too.
        let seconds = match r.interval {
            Some(serde_json::Value::String(s)) => s.trim().parse().ok(),
            Some(serde_json::Value::Number(n)) => n.as_u64(),
            _ => None,
        }
        .unwrap_or(5)
        .clamp(1, 60);
        Ok(DeviceCode {
            verification_url: format!("{}/codex/device", self.issuer),
            user_code: r.user_code,
            device_auth_id: r.device_auth_id,
            interval: Duration::from_secs(seconds),
        })
    }

    /// Step 2: wait for the person to approve, then exchange the code for tokens. Gives up when the
    /// code expires.
    pub async fn complete_device_code(
        &self,
        code: &DeviceCode,
        lifetime: Duration,
    ) -> Result<Tokens, LoginError> {
        let deadline = tokio::time::Instant::now() + lifetime;
        let poll = serde_json::json!({"device_auth_id": code.device_auth_id, "user_code": code.user_code});
        let approved: CodeResponse = loop {
            let (status, bytes) = self
                .post("/api/accounts/deviceauth/token", Body::Json(poll.clone()))
                .await?;
            if status.is_success() {
                break serde_json::from_slice(&bytes).map_err(|_| LoginError::Unavailable)?;
            }
            if status != reqwest::StatusCode::FORBIDDEN && status != reqwest::StatusCode::NOT_FOUND {
                return Err(LoginError::Unavailable);
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(LoginError::Expired);
            }
            tokio::time::sleep(code.interval.min(deadline - now)).await;
        };
        let redirect_uri = format!("{}/deviceauth/callback", self.issuer);
        let form = [
            ("grant_type", "authorization_code"),
            ("client_id", CLIENT_ID),
            ("code", approved.authorization_code.as_str()),
            ("redirect_uri", redirect_uri.as_str()),
            ("code_verifier", approved.code_verifier.as_str()),
        ];
        // One attempt only: a lost answer may already have consumed the one-time code.
        let (status, bytes) = self.post("/oauth/token", Body::Form(&form)).await?;
        if !status.is_success() {
            return Err(LoginError::Unavailable);
        }
        let t: TokenResponse = serde_json::from_slice(&bytes).map_err(|_| LoginError::Unavailable)?;
        let (Some(id_token), Some(access_token), Some(refresh_token)) =
            (t.id_token, t.access_token, t.refresh_token)
        else {
            return Err(LoginError::Unavailable);
        };
        let account_id = account_id(&id_token).ok_or(LoginError::NoAccount)?;
        Ok(Tokens {
            id_token,
            access_token,
            refresh_token,
            account_id,
        })
    }

    /// New tokens from the refresh token. Refresh tokens rotate: the caller must keep the result.
    pub async fn refresh(&self, tokens: &Tokens) -> Result<Tokens, LoginError> {
        let body = serde_json::json!({
            "grant_type": "refresh_token",
            "client_id": CLIENT_ID,
            "refresh_token": tokens.refresh_token,
        });
        let (status, bytes) = self.post("/oauth/token", Body::Json(body)).await?;
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::BAD_REQUEST {
            return Err(LoginError::SignInAgain);
        }
        if !status.is_success() {
            return Err(LoginError::Unavailable);
        }
        let t: TokenResponse = serde_json::from_slice(&bytes).map_err(|_| LoginError::Unavailable)?;
        let id_token = t.id_token.unwrap_or_else(|| tokens.id_token.clone());
        // Stay on the account the user chose; a refresh never moves to another one.
        if account_id(&id_token).as_deref() != Some(tokens.account_id.as_str()) {
            return Err(LoginError::SignInAgain);
        }
        Ok(Tokens {
            id_token,
            access_token: t.access_token.ok_or(LoginError::Unavailable)?,
            refresh_token: t.refresh_token.unwrap_or_else(|| tokens.refresh_token.clone()),
            account_id: tokens.account_id.clone(),
        })
    }

    /// Revokes the refresh token at sign-out. Forgetting the tokens does not wait on this.
    pub async fn revoke(&self, tokens: &Tokens) -> Result<(), LoginError> {
        let body = serde_json::json!({
            "token": tokens.refresh_token,
            "token_type_hint": "refresh_token",
            "client_id": CLIENT_ID,
        });
        let (status, _) = self.post("/oauth/revoke", Body::Json(body)).await?;
        status.is_success().then_some(()).ok_or(LoginError::Unavailable)
    }
}

enum Body<'a> {
    Json(serde_json::Value),
    Form(&'a [(&'a str, &'a str)]),
}

fn claims(jwt: &str) -> Option<serde_json::Value> {
    let payload = jwt.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The ChatGPT account the ID token names (`https://api.openai.com/auth.chatgpt_account_id`).
pub fn account_id(id_token: &str) -> Option<String> {
    claims(id_token)?
        .get("https://api.openai.com/auth")?
        .get("chatgpt_account_id")?
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// When the access token expires, in Unix seconds, if it says.
pub fn expires_at(access_token: &str) -> Option<u64> {
    claims(access_token)?.get("exp")?.as_u64()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    pub fn jwt(claims: serde_json::Value) -> String {
        let enc = |v: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v);
        format!(
            "{}.{}.sig",
            enc(b"{\"alg\":\"none\"}"),
            enc(claims.to_string().as_bytes())
        )
    }

    /// A scripted issuer: answers each request in order and records (path, body).
    async fn issuer(
        script: Vec<(&'static str, String)>,
    ) -> (std::net::SocketAddr, Arc<Mutex<Vec<(String, String)>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            for (status, body) in script {
                let (mut s, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(s.read_u8().await.unwrap());
                }
                let head = String::from_utf8(head).unwrap();
                let path = head.split(' ').nth(1).unwrap().to_owned();
                let n: usize = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length: ")
                            .map(|v| v.trim().parse().unwrap())
                    })
                    .unwrap_or(0);
                let mut req = vec![0; n];
                s.read_exact(&mut req).await.unwrap();
                log.lock().unwrap().push((path, String::from_utf8(req).unwrap()));
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                s.write_all(resp.as_bytes()).await.unwrap();
            }
        });
        (addr, seen)
    }

    fn id_token(account: &str) -> String {
        jwt(serde_json::json!({"https://api.openai.com/auth": {"chatgpt_account_id": account}}))
    }

    #[tokio::test]
    async fn e6_device_sign_in_polls_until_approved_and_exchanges_the_code_once() {
        let tokens = serde_json::json!({"id_token": id_token("acct-1"), "access_token": "synthetic-access", "refresh_token": "synthetic-refresh"});
        let (addr, seen) = issuer(vec![
            (
                "200 OK",
                r#"{"device_auth_id":"dev-1","user_code":"ABCD-1234","interval":"1"}"#.into(),
            ),
            ("403 Forbidden", "{}".into()),
            (
                "200 OK",
                r#"{"authorization_code":"code-1","code_challenge":"c","code_verifier":"verifier-1"}"#.into(),
            ),
            ("200 OK", tokens.to_string()),
        ])
        .await;
        let client = LoginClient::loopback(addr).unwrap();
        let code = client.request_device_code().await.unwrap();
        assert_eq!(code.user_code, "ABCD-1234");
        assert_eq!(code.verification_url, format!("http://{addr}/codex/device"));
        let signed_in = client
            .complete_device_code(&code, Duration::from_secs(10))
            .await
            .unwrap();
        assert_eq!(signed_in.account_id, "acct-1");
        assert_eq!(signed_in.refresh_token, "synthetic-refresh");
        assert!(
            !format!("{signed_in:?}").contains("synthetic"),
            "Debug hides tokens"
        );
        let seen = seen.lock().unwrap().clone();
        assert_eq!(
            seen[0],
            (
                "/api/accounts/deviceauth/usercode".into(),
                format!(r#"{{"client_id":"{CLIENT_ID}"}}"#)
            )
        );
        assert_eq!(seen[1].0, "/api/accounts/deviceauth/token");
        assert_eq!(seen[3].0, "/oauth/token");
        let form = &seen[3].1;
        for part in [
            "grant_type=authorization_code",
            "code=code-1",
            "code_verifier=verifier-1",
            "client_id=app_",
        ] {
            assert!(form.contains(part), "{form}");
        }
        assert_eq!(seen.len(), 4);
    }

    #[tokio::test]
    async fn sc_31_an_unapproved_code_expires_and_a_refused_refresh_needs_a_new_sign_in() {
        let (addr, _) = issuer(vec![
            (
                "200 OK",
                r#"{"device_auth_id":"d","user_code":"U","interval":"1"}"#.into(),
            ),
            ("403 Forbidden", "{}".into()),
            ("403 Forbidden", "{}".into()),
            ("403 Forbidden", "{}".into()),
        ])
        .await;
        let client = LoginClient::loopback(addr).unwrap();
        let code = client.request_device_code().await.unwrap();
        assert_eq!(
            client
                .complete_device_code(&code, Duration::from_millis(1500))
                .await,
            Err(LoginError::Expired)
        );
        let tokens = Tokens {
            id_token: id_token("acct-1"),
            access_token: "a".into(),
            refresh_token: "r".into(),
            account_id: "acct-1".into(),
        };
        let (addr, _) = issuer(vec![(
            "400 Bad Request",
            r#"{"error":"invalid_grant","echo":"r"}"#.into(),
        )])
        .await;
        assert_eq!(
            LoginClient::loopback(addr).unwrap().refresh(&tokens).await,
            Err(LoginError::SignInAgain)
        );
        let (addr, _) = issuer(vec![("404 Not Found", "{}".into())]).await;
        assert_eq!(
            LoginClient::loopback(addr).unwrap().request_device_code().await,
            Err(LoginError::NotEnabled)
        );
    }

    #[tokio::test]
    async fn inv_18_refresh_rotates_tokens_and_never_moves_to_another_account() {
        let tokens = Tokens {
            id_token: id_token("acct-1"),
            access_token: "old-access".into(),
            refresh_token: "old-refresh".into(),
            account_id: "acct-1".into(),
        };
        let rotated = serde_json::json!({"access_token":"new-access","refresh_token":"new-refresh"});
        let (addr, seen) = issuer(vec![("200 OK", rotated.to_string())]).await;
        let fresh = LoginClient::loopback(addr)
            .unwrap()
            .refresh(&tokens)
            .await
            .unwrap();
        assert_eq!(
            (fresh.access_token.as_str(), fresh.refresh_token.as_str()),
            ("new-access", "new-refresh")
        );
        let body: serde_json::Value = serde_json::from_str(&seen.lock().unwrap()[0].1).unwrap();
        assert_eq!(body["grant_type"], "refresh_token");
        assert_eq!(body["refresh_token"], "old-refresh");
        let other = serde_json::json!({"id_token": id_token("acct-2"), "access_token":"x"});
        let (addr, _) = issuer(vec![("200 OK", other.to_string())]).await;
        assert_eq!(
            LoginClient::loopback(addr).unwrap().refresh(&tokens).await,
            Err(LoginError::SignInAgain)
        );
    }

    #[tokio::test]
    async fn sign_out_revokes_the_refresh_token() {
        let tokens = Tokens {
            id_token: id_token("acct-1"),
            access_token: "a".into(),
            refresh_token: "to-revoke".into(),
            account_id: "acct-1".into(),
        };
        let (addr, seen) = issuer(vec![("200 OK", "{}".into())]).await;
        LoginClient::loopback(addr)
            .unwrap()
            .revoke(&tokens)
            .await
            .unwrap();
        let (path, body) = seen.lock().unwrap()[0].clone();
        assert_eq!(path, "/oauth/revoke");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(
            (body["token"].as_str(), body["token_type_hint"].as_str()),
            (Some("to-revoke"), Some("refresh_token"))
        );
    }

    #[test]
    fn claims_name_the_account_and_expiry() {
        assert_eq!(account_id(&id_token("acct-9")).as_deref(), Some("acct-9"));
        assert_eq!(account_id("not.a.jwt"), None);
        assert_eq!(
            expires_at(&jwt(serde_json::json!({"exp": 1900000000}))),
            Some(1_900_000_000)
        );
        assert_eq!(ISSUER, "https://auth.openai.com");
    }

    #[tokio::test]
    async fn inv_05_tokens_travel_only_over_https_and_never_follow_a_redirect() {
        let (target, seen) = issuer(vec![("200 OK", "{}".into())]).await;
        let mut plain = LoginClient::new().unwrap();
        plain.issuer = format!("http://{target}");
        assert_eq!(plain.request_device_code().await, Err(LoginError::Unavailable));
        // The status line carries the Location header to the second issuer, which must stay unused.
        let location: &'static str = Box::leak(
            format!("307 Temporary Redirect\r\nLocation: http://{target}/api/accounts/deviceauth/usercode")
                .into_boxed_str(),
        );
        let (addr, _) = issuer(vec![(location, String::new())]).await;
        let mut redirected = LoginClient::loopback(addr).unwrap();
        redirected.issuer = format!("http://{addr}");
        assert_eq!(
            redirected.request_device_code().await,
            Err(LoginError::Unavailable)
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            seen.lock().unwrap().is_empty(),
            "the plain-HTTP or redirect target was contacted"
        );
    }
}
