//! HTTP for the engine and the host, on tokio.
//!
//! Wasm threads never run on tokio workers: they hand a request to the runtime and block on a
//! oneshot reply. The `.ROBLOSECURITY` cookie is attached to `*.roblox.com` requests only and is
//! never logged (request logging prints method, URL and header names, not values).

use std::path::PathBuf;
use std::time::Duration;

use tokio::runtime::Handle;
use wasmtime::bail;
use wasmtime::error::Context as _;

/// Browser-like user agent; the engine and its web APIs expect to be talking to a browser.
pub const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36";

/// Origin the web client normally runs on.
pub const PAGE_ORIGIN: &str = "https://play.roblox.com";

/// An HTTP request.
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub timeout: Option<Duration>,
    /// Send cookies (`withCredentials` / `credentials: "include"`). The login cookie is only
    /// ever sent to `*.roblox.com`.
    pub credentials: bool,
}

/// An HTTP response, fully buffered.
#[derive(Debug, Clone, Default)]
pub struct Response {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub final_url: String,
}

impl Response {
    /// `XMLHttpRequest.getAllResponseHeaders()` format.
    #[must_use]
    pub fn header_block(&self) -> String {
        let mut s = String::new();
        for (k, v) in &self.headers {
            s.push_str(&k.to_ascii_lowercase());
            s.push_str(": ");
            s.push_str(v);
            s.push_str("\r\n");
        }
        s
    }
}

/// Shared HTTP client.
#[derive(Clone)]
pub struct Net {
    handle: Handle,
    client: reqwest::Client,
    cookie: Option<String>,
}

impl std::fmt::Debug for Net {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Net")
            .field("has_cookie", &self.cookie.is_some())
            .finish_non_exhaustive()
    }
}

/// Whether `url` points at a host that should get the login cookie.
#[must_use]
pub fn is_roblox_host(url: &str) -> bool {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|h| h == "roblox.com" || h.ends_with(".roblox.com"))
}

impl Net {
    /// `cookie` is the raw `.ROBLOSECURITY` value.
    pub fn new(handle: Handle, cookie: Option<String>) -> wasmtime::Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self {
            handle,
            client,
            cookie,
        })
    }

    /// Tokio handle.
    #[must_use]
    pub fn handle(&self) -> &Handle {
        &self.handle
    }

    /// `.ROBLOSECURITY=<val>` header value if `url` is a `*.roblox.com` host and a cookie is set.
    #[must_use]
    pub(crate) fn cookie_header_for(&self, url: &str) -> Option<String> {
        if !is_roblox_host(url) {
            return None;
        }
        self.cookie
            .as_deref()
            .map(|c| format!(".ROBLOSECURITY={c}"))
    }

    /// Perform `req` on tokio.
    pub async fn fetch(&self, req: Request) -> wasmtime::Result<Response> {
        let method =
            reqwest::Method::from_bytes(req.method.as_bytes()).unwrap_or(reqwest::Method::GET);
        let mut rb = self.client.request(method.clone(), &req.url);
        let roblox = is_roblox_host(&req.url);
        let mut cookie_extra = None;
        let mut have_origin = false;
        for (k, v) in &req.headers {
            let lk = k.to_ascii_lowercase();
            if lk == "cookie" {
                cookie_extra = Some(v.clone());
                continue;
            }
            // Headers a browser would not let script set.
            if matches!(
                lk.as_str(),
                "host" | "content-length" | "connection" | "user-agent"
            ) {
                continue;
            }
            have_origin |= lk == "origin";
            rb = rb.header(k, v);
        }
        if roblox {
            if req.credentials
                && let Some(c) = &self.cookie
            {
                let mut v = format!(".ROBLOSECURITY={c}");
                if let Some(extra) = cookie_extra {
                    v = format!("{extra}; {v}");
                }
                rb = rb.header(reqwest::header::COOKIE, v);
            }
            if !have_origin {
                rb = rb.header(reqwest::header::ORIGIN, PAGE_ORIGIN);
            }
            rb = rb.header(reqwest::header::REFERER, format!("{PAGE_ORIGIN}/"));
        }
        if let Some(t) = req.timeout {
            rb = rb.timeout(t);
        }
        if let Some(b) = req.body {
            rb = rb.body(b);
        }
        tracing::debug!(
            "http {} {} headers=[{}]",
            method,
            redact_url(&req.url),
            req.headers
                .iter()
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>()
                .join(",")
        );
        let resp = rb
            .send()
            .await
            // reqwest's message embeds the full URL, query string included.
            .map_err(reqwest::Error::without_url)
            .with_context(|| format!("{method} {}", redact_url(&req.url)))?;
        let status = resp.status();
        let final_url = resp.url().to_string();
        let headers = resp
            .headers()
            .iter()
            .filter(|(k, _)| k.as_str() != "set-cookie")
            .map(|(k, v)| {
                (
                    k.as_str().to_owned(),
                    String::from_utf8_lossy(v.as_bytes()).into_owned(),
                )
            })
            .collect();
        let body = resp
            .bytes()
            .await
            .map_err(reqwest::Error::without_url)
            .with_context(|| format!("{method} {}", redact_url(&req.url)))?
            .to_vec();
        tracing::debug!(
            "http {} {} -> {} ({} bytes)",
            method,
            redact_url(&req.url),
            status.as_u16(),
            body.len()
        );
        Ok(Response {
            status: status.as_u16(),
            status_text: status.canonical_reason().unwrap_or("").to_owned(),
            headers,
            body,
            final_url,
        })
    }

    /// Run `req` on tokio and block the calling (non-tokio) thread until it finishes.
    pub fn fetch_blocking(&self, req: Request) -> wasmtime::Result<Response> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let this = self.clone();
        self.handle.spawn(async move {
            let _ = tx.send(this.fetch(req).await);
        });
        rx.blocking_recv().context("http task dropped")?
    }

    /// Run `req` on tokio and call `done` with the result on a tokio worker.
    pub fn fetch_async(
        &self,
        req: Request,
        done: impl FnOnce(wasmtime::Result<Response>) + Send + 'static,
    ) {
        let this = self.clone();
        self.handle
            .spawn(async move { done(this.fetch(req).await) });
    }

    /// GET a JSON document.
    pub async fn get_json(&self, url: &str) -> wasmtime::Result<serde_json::Value> {
        let r = self
            .fetch(Request {
                method: "GET".into(),
                url: url.into(),
                credentials: true,
                ..Request::default()
            })
            .await?;
        if !(200..300).contains(&r.status) {
            bail!("GET {} -> HTTP {}", redact_url(url), r.status);
        }
        Ok(serde_json::from_slice(&r.body)?)
    }

    /// GET `url`, caching the body at `path` (when given) and serving later calls from there.
    pub async fn get_cached(&self, url: &str, path: Option<PathBuf>) -> wasmtime::Result<Vec<u8>> {
        self.get_cached_with_progress(url, path, |_, _| {}).await
    }

    /// GET `url` with streaming download progress callbacks `(downloaded_bytes, total_bytes)`,
    /// caching the body at `path` (when given) and serving later calls from there.
    pub async fn get_cached_with_progress(
        &self,
        url: &str,
        path: Option<PathBuf>,
        mut on_progress: impl FnMut(u64, Option<u64>),
    ) -> wasmtime::Result<Vec<u8>> {
        if let Some(p) = &path
            && let Ok(data) = tokio::fs::read(p).await
        {
            return Ok(data);
        }
        let mut resp = self
            .client
            .get(url)
            .send()
            .await
            .map_err(reqwest::Error::without_url)
            .with_context(|| format!("GET {}", redact_url(url)))?;
        let status = resp.status();
        if !status.is_success() {
            bail!("GET {} -> HTTP {}", redact_url(url), status.as_u16());
        }
        let total = resp.content_length();
        let mut body = Vec::with_capacity(usize::try_from(total.unwrap_or(0)).unwrap_or(0));
        let mut downloaded: u64 = 0;
        let mut last_report = std::time::Instant::now();
        on_progress(0, total);
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(reqwest::Error::without_url)
            .with_context(|| format!("GET {}", redact_url(url)))?
        {
            body.extend_from_slice(&chunk);
            downloaded += chunk.len() as u64;
            if last_report.elapsed() >= Duration::from_millis(50) {
                on_progress(downloaded, total);
                last_report = std::time::Instant::now();
            }
        }
        on_progress(downloaded, total.or(Some(downloaded)));
        if let Some(p) = &path {
            if let Some(dir) = p.parent() {
                let _ = tokio::fs::create_dir_all(dir).await;
            }
            let tmp = p.with_extension("part");
            if tokio::fs::write(&tmp, &body).await.is_ok() {
                let _ = tokio::fs::rename(&tmp, p).await;
            }
        }
        Ok(body)
    }
}

/// Drop the query string from a URL for logs and errors.
#[must_use]
pub fn redact_url(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_hides_cookie() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let net = Net::new(rt.handle().clone(), Some("SECRET-COOKIE-VALUE".into())).unwrap();
        let shown = format!("{net:?}");
        assert!(!shown.contains("SECRET-COOKIE-VALUE"), "{shown}");
    }

    #[test]
    fn redacts_query() {
        assert_eq!(
            redact_url("https://assetdelivery.roblox.com/v1/asset?id=1&token=x"),
            "https://assetdelivery.roblox.com/v1/asset"
        );
    }

    #[test]
    fn cookie_hosts() {
        assert!(is_roblox_host("https://www.roblox.com/x"));
        assert!(is_roblox_host(
            "https://users.roblox.com/v1/users/authenticated"
        ));
        assert!(!is_roblox_host("https://setup.rbxcdn.com/x"));
        assert!(!is_roblox_host("https://roblox.com.evil.example/"));
        assert!(!is_roblox_host("https://evilroblox.com/"));
    }
}
