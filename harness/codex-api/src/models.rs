//! Subscription-only extraction of the pinned Codex models endpoint and account headers.
//! The caller supplies credentials from the protected login flow for the selected account.
use http::{HeaderMap, HeaderValue, StatusCode, header::AUTHORIZATION};
use serde::Deserialize;
use std::time::Duration;

const MODELS_URL: &str = "https://chatgpt.com/backend-api/codex/models";
const MAX_CATALOG_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, PartialEq)]
pub enum CatalogError {
    AuthRequired,
    AccessDenied,
    SubscriptionLimited {
        windows: Vec<crate::RateLimitSnapshot>,
        retry_after_seconds: Option<u64>,
    },
    /// The provider answered with another 4xx status, for example to a request it does not accept.
    Rejected {
        status: u16,
    },
    Unavailable,
    InvalidCatalog,
}

#[derive(Debug, PartialEq, Deserialize)]
pub struct ModelInfo {
    pub slug: String,
    pub default_reasoning_level: Option<String>,
    pub supported_reasoning_levels: Vec<ReasoningEffortPreset>,
}

#[derive(Debug, PartialEq, Deserialize)]
pub struct ReasoningEffortPreset {
    pub effort: String,
}

#[derive(Deserialize)]
struct ModelsResponse {
    models: Vec<ModelInfo>,
}

pub struct ModelsClient {
    client: reqwest::Client,
    auth: HeaderMap,
    url: String,
}

fn transport() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
}

impl ModelsClient {
    pub fn new(access_token: &str, account_id: &str) -> Result<Self, CatalogError> {
        let client = transport()
            .https_only(true)
            .build()
            .map_err(|_| CatalogError::Unavailable)?;
        Ok(Self {
            client,
            auth: account_headers(access_token, account_id)?,
            url: MODELS_URL.into(),
        })
    }

    /// A client for a synthetic loopback server. Only test builds can construct one.
    #[cfg(any(test, feature = "loopback"))]
    pub fn loopback(
        addr: std::net::SocketAddr,
        access_token: &str,
        account_id: &str,
    ) -> Result<Self, CatalogError> {
        if !addr.ip().is_loopback() {
            return Err(CatalogError::Unavailable);
        }
        Ok(Self {
            client: transport().build().map_err(|_| CatalogError::Unavailable)?,
            auth: account_headers(access_token, account_id)?,
            url: format!("http://{addr}/models"),
        })
    }

    pub async fn list_models(&self) -> Result<Vec<ModelInfo>, CatalogError> {
        self.fetch(&self.url, MAX_CATALOG_BYTES).await
    }

    async fn fetch(&self, url: &str, limit: usize) -> Result<Vec<ModelInfo>, CatalogError> {
        let mut response = self
            .client
            .get(url)
            .query(&[("client_version", crate::CLIENT_VERSION)])
            .headers(self.auth.clone())
            .send()
            .await
            .map_err(|_| CatalogError::Unavailable)?;
        let status = response.status();
        if !status.is_success() {
            return Err(match status {
                StatusCode::UNAUTHORIZED => CatalogError::AuthRequired,
                StatusCode::FORBIDDEN => CatalogError::AccessDenied,
                StatusCode::TOO_MANY_REQUESTS => CatalogError::SubscriptionLimited {
                    windows: crate::parse_all_rate_limits(response.headers())
                        .into_iter()
                        .filter(crate::rate_limits::has_rate_limit_data)
                        .collect(),
                    retry_after_seconds: response
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.parse().ok()),
                },
                s if s.is_client_error() => CatalogError::Rejected { status: s.as_u16() },
                _ => CatalogError::Unavailable,
            });
        }
        if response.content_length().is_some_and(|len| len > limit as u64) {
            return Err(CatalogError::InvalidCatalog);
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| CatalogError::Unavailable)? {
            if chunk.len() > limit - body.len() {
                return Err(CatalogError::InvalidCatalog);
            }
            body.extend_from_slice(&chunk);
        }
        // Validate Unicode in provider extensions before typed deserialization ignores them.
        serde_json::from_slice::<serde_json::Value>(&body).map_err(|_| CatalogError::InvalidCatalog)?;
        let catalog =
            serde_json::from_slice::<ModelsResponse>(&body).map_err(|_| CatalogError::InvalidCatalog)?;
        Ok(catalog.models)
    }
}

pub(crate) fn account_headers(token: &str, account: &str) -> Result<HeaderMap, CatalogError> {
    let mut headers = HeaderMap::new();
    if [token, account]
        .iter()
        .any(|s| s.is_empty() || s.bytes().any(|b| !b.is_ascii_graphic()))
    {
        return Err(CatalogError::AuthRequired);
    }
    for (name, value) in [
        (AUTHORIZATION.as_str(), format!("Bearer {token}")),
        ("chatgpt-account-id", account.to_owned()),
    ] {
        let mut value = HeaderValue::from_str(&value).map_err(|_| CatalogError::AuthRequired)?;
        value.set_sensitive(true);
        headers.insert(name, value);
    }
    Ok(headers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    async fn fixture(response: &str, limit: usize) -> (Result<Vec<ModelInfo>, CatalogError>, String) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/models", listener.local_addr().unwrap());
        let response = response.to_owned();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                header.push(socket.read_u8().await.unwrap());
                assert!(header.len() < 4096);
            }
            socket.write_all(response.as_bytes()).await.unwrap();
            String::from_utf8(header).unwrap()
        });
        let client = ModelsClient {
            client: transport().build().unwrap(),
            auth: account_headers("synthetic-token", "fixture-account").unwrap(),
            url: url.clone(),
        };
        (client.fetch(&url, limit).await, server.await.unwrap())
    }

    #[tokio::test]
    async fn sc_28_catalog_uses_account_and_reports_exact_slugs_and_efforts() {
        let (models, request) = fixture(concat!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n",
            r#"{"models":[{"slug":"fixture-model","display_name":"Other","supported_reasoning_levels":[{"effort":"low"}],"additional_speed_tiers":["fast"]}]}"#), 1024).await;
        let model = &models.unwrap()[0];
        assert_eq!(model.slug, "fixture-model");
        assert_eq!(model.default_reasoning_level, None);
        assert_eq!(
            model.supported_reasoning_levels,
            [ReasoningEffortPreset { effort: "low".into() }]
        );
        assert!(
            request.starts_with("GET /models?client_version=0.170.0 "),
            "{request}"
        );
        assert!(request.contains("\r\nauthorization: Bearer synthetic-token\r\n"));
        assert!(request.contains("\r\nchatgpt-account-id: fixture-account\r\n"));
    }

    #[tokio::test]
    async fn inv_05_catalog_bounds_chunked_input_and_validates_ignored_fields() {
        let chunked = concat!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n",
            "8\r\n{\"models\r\n5\r\n\":[]}\r\n0\r\n\r\n"
        );
        assert_eq!(fixture(chunked, 13).await.0, Ok(Vec::new()));
        assert_eq!(fixture(chunked, 8).await.0, Err(CatalogError::InvalidCatalog));
        assert_eq!(
            fixture("HTTP/1.1 200 OK\r\nContent-Length: 200\r\n\r\n", 100)
                .await
                .0,
            Err(CatalogError::InvalidCatalog)
        );
        assert_eq!(
            fixture(
                "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"models\":[],\"ignored\":\"\\ud800\"}",
                100
            )
            .await
            .0,
            Err(CatalogError::InvalidCatalog)
        );
    }

    #[tokio::test]
    async fn sc_31_catalog_distinguishes_login_entitlement_and_retry_guidance() {
        for (status, expected) in [
            ("401 Unauthorized", CatalogError::AuthRequired),
            ("403 Forbidden", CatalogError::AccessDenied),
            (
                "429 Too Many Requests",
                CatalogError::SubscriptionLimited {
                    windows: Vec::new(),
                    retry_after_seconds: Some(73),
                },
            ),
            ("400 Bad Request", CatalogError::Rejected { status: 400 }),
            ("404 Not Found", CatalogError::Rejected { status: 404 }),
            ("302 Found", CatalogError::Unavailable),
            ("503 Service Unavailable", CatalogError::Unavailable),
        ] {
            let (result, _) = fixture(
                &format!("HTTP/1.1 {status}\r\nRetry-After: 73\r\nContent-Length: 0\r\n\r\n"),
                1024,
            )
            .await;
            assert_eq!(result, Err(expected));
        }
        let quota = fixture(concat!("HTTP/1.1 429 Too Many Requests\r\n",
            "X-Codex-Primary-Used-Percent: 100\r\nX-Codex-Primary-Reset-At: 12345\r\nContent-Length: 0\r\n\r\n"), 100).await.0;
        let Err(CatalogError::SubscriptionLimited {
            windows,
            retry_after_seconds: None,
        }) = quota
        else {
            panic!()
        };
        assert_eq!(windows[0].primary.as_ref().unwrap().resets_at, Some(12345));
    }

    #[tokio::test]
    async fn inv_05_models_redirect_never_receives_the_account_headers() {
        let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let location = target.local_addr().unwrap();
        let receiver = tokio::spawn(async move {
            let (mut s, _) = target.accept().await.unwrap();
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\n\r\n{\"models\":[]}")
                .await
                .unwrap();
        });
        let result = fixture(&format!("HTTP/1.1 307 Temporary Redirect\r\nLocation: http://{location}/forwarded\r\nContent-Length: 0\r\n\r\n"),100).await;
        assert_eq!(result.0, Err(CatalogError::Unavailable));
        assert!(!receiver.is_finished());
        receiver.abort();
    }

    #[tokio::test]
    async fn inv_05_subscription_client_requires_private_headers_and_https() {
        for (t, a) in [("", "test"), ("test", ""), ("bad\r\n", "ok"), ("ok", "bad id")] {
            assert!(matches!(ModelsClient::new(t, a), Err(CatalogError::AuthRequired)));
        }
        let client = ModelsClient::new("marker", "private-account").unwrap();
        assert!(client.auth.values().all(HeaderValue::is_sensitive));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/models", listener.local_addr().unwrap());
        // Reject HTTP before connect. Use a separate timeout to catch a client that actually sends.
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(1), client.fetch(&url, 10))
                .await
                .unwrap(),
            Err(CatalogError::Unavailable)
        );
        assert_eq!(MODELS_URL, "https://chatgpt.com/backend-api/codex/models");
    }
}
