//! Roblox session management: `.ROBLOSECURITY` validation, `roblox-player:` auth-ticket
//! redemption, and interactive browser sign-in over Chrome `DevTools` Protocol (CDP).
//!
//! Raw cookie values and auth tickets are never logged, formatted into errors, or passed on any
//! command line.

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, bail};
use futures_util::{SinkExt as _, StreamExt};
use reqwest::header::{CONTENT_TYPE, COOKIE, HeaderValue, ORIGIN, REFERER, SET_COOKIE};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt as _;
use tokio_tungstenite::tungstenite::Message;

const USERS_AUTHENTICATED_URL: &str = "https://users.roblox.com/v1/users/authenticated";
const AUTH_TICKET_REDEEM_URL: &str = "https://auth.roblox.com/v1/authentication-ticket/redeem";
const QUICK_LOGIN_CREATE_URL: &str = "https://apis.roblox.com/auth-token-service/v1/login/create";
const QUICK_LOGIN_STATUS_URL: &str = "https://apis.roblox.com/auth-token-service/v1/login/status";
const QUICK_LOGIN_CANCEL_URL: &str = "https://apis.roblox.com/auth-token-service/v1/login/cancel";
const QUICK_LOGIN_BASE_URL: &str = "https://apis.roblox.com/auth-token-service";
const AUTH_V2_LOGIN_URL: &str = "https://auth.roblox.com/v2/login";
pub(crate) const QUICK_LOGIN_CONFIRM_URL: &str =
    "https://www.roblox.com/crossdevicelogin/ConfirmCode";
const LOGIN_URL: &str = "https://www.roblox.com/login";

const CHROMIUM_CANDIDATES: &[&str] = &[
    "google-chrome-stable",
    "google-chrome",
    "chromium",
    "chromium-browser",
    "brave-browser",
    "brave",
    "microsoft-edge-stable",
    "microsoft-edge",
    "vivaldi-stable",
    "vivaldi",
];

/// Authenticated Roblox account returned by `users.roblox.com/v1/users/authenticated`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AuthenticatedUser {
    pub(crate) id: u64,
    pub(crate) name: String,
    #[serde(rename = "displayName")]
    pub(crate) display_name: String,
}

/// Result of checking the stored `.ROBLOSECURITY` cookie against Roblox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AuthCheck {
    /// No cookie file exists (or it is empty).
    Missing,
    /// Cookie is valid for this user.
    Valid(AuthenticatedUser),
    /// Cookie was rejected (HTTP 401/403).
    Invalid,
    /// Network or upstream error; cookie validity is unknown and should not be wiped.
    NetworkError(String),
}

/// Outcome of an interactive browser sign-in flow.
#[derive(Debug)]
pub(crate) enum BrowserLoginOutcome {
    SignedIn(AuthenticatedUser),
    Cancelled,
}

/// Active Roblox Quick Login ("Log in with Another Device") session.
#[derive(Debug, Clone)]
pub(crate) struct QuickLoginSession {
    pub(crate) code: String,
    pub(crate) private_key: SecretString,
    /// Official 330×330 PNG QR code served by Roblox, if fetched successfully.
    pub(crate) qr_png: Option<Vec<u8>>,
}

/// Poll result from `auth-token-service/v1/login/status`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum QuickLoginStatus {
    /// Waiting for the user to scan the QR or enter the code.
    Created,
    /// User entered/scanned the code on another device; waiting for confirmation.
    UserLinked { account_name: Option<String> },
    /// User approved the login; ready to redeem for `.ROBLOSECURITY`.
    Validated,
    /// Code expired or was cancelled on the other device.
    ExpiredOrCancelled,
}

/// Wrapper for sensitive tokens so `Debug` output never reveals the value.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct SecretString(String);

impl SecretString {
    pub(crate) fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretString([REDACTED])")
    }
}

/// Path to the per-account cookie file (`<secrets_dir>/<user_id>`).
pub(crate) fn account_cookie_path(secrets_dir: &Path, user_id: u64) -> PathBuf {
    secrets_dir.join(user_id.to_string())
}

/// Synchronous presence check (used during fast startup readiness probing).
pub(crate) fn has_account_cookie(secrets_dir: &Path, user_id: u64) -> bool {
    std::fs::metadata(account_cookie_path(secrets_dir, user_id))
        .is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// Reads the stored `.ROBLOSECURITY` cookie for `user_id` synchronously (used to pipe to
/// `charon-player --cookie-stdin`).
pub(crate) fn read_account_cookie_blocking(
    secrets_dir: &Path,
    user_id: u64,
) -> Option<SecretString> {
    let text = std::fs::read_to_string(account_cookie_path(secrets_dir, user_id)).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| SecretString::new(trimmed))
}

async fn read_account_cookie(secrets_dir: &Path, user_id: u64) -> Option<SecretString> {
    let text = tokio::fs::read_to_string(account_cookie_path(secrets_dir, user_id))
        .await
        .ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| SecretString::new(trimmed))
}

/// Atomically writes `<secrets_dir>/<user_id>` with mode `0600` inside a `0700` directory.
pub(crate) async fn write_account_cookie(
    secrets_dir: &Path,
    user_id: u64,
    cookie: &SecretString,
) -> anyhow::Result<()> {
    tokio::fs::create_dir_all(secrets_dir)
        .await
        .with_context(|| format!("creating {}", secrets_dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        tokio::fs::set_permissions(secrets_dir, std::fs::Permissions::from_mode(0o700))
            .await
            .with_context(|| format!("setting permissions on {}", secrets_dir.display()))?;
    }

    let tmp = secrets_dir.join(format!(".{user_id}.tmp.{}", std::process::id()));
    let mut opts = tokio::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    opts.mode(0o600);

    let mut file = opts
        .open(&tmp)
        .await
        .with_context(|| format!("creating temp cookie file in {}", secrets_dir.display()))?;
    file.write_all(cookie.expose().as_bytes()).await?;
    file.flush().await?;
    drop(file);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        tokio::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).await?;
    }

    let final_path = account_cookie_path(secrets_dir, user_id);
    tokio::fs::rename(&tmp, &final_path)
        .await
        .with_context(|| format!("replacing {}", final_path.display()))?;
    Ok(())
}

/// Deletes `<secrets_dir>/<user_id>` if it exists.
pub(crate) async fn delete_account_cookie(secrets_dir: &Path, user_id: u64) -> anyhow::Result<()> {
    let path = account_cookie_path(secrets_dir, user_id);
    match tokio::fs::remove_file(&path).await {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("removing {}", path.display())),
    }
}

fn http_client() -> anyhow::Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36")
        .build()
        .context("building HTTP client")
}

/// Validates a cookie value against `users.roblox.com/v1/users/authenticated`.
pub(crate) async fn validate_cookie(cookie: &SecretString) -> AuthCheck {
    let client = match http_client() {
        Ok(c) => c,
        Err(e) => return AuthCheck::NetworkError(e.to_string()),
    };
    let Ok(header_val) = HeaderValue::from_str(&format!(".ROBLOSECURITY={}", cookie.expose()))
    else {
        return AuthCheck::Invalid;
    };

    let resp = match client
        .get(USERS_AUTHENTICATED_URL)
        .header(COOKIE, header_val)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => return AuthCheck::NetworkError(format!("request failed: {e}")),
    };

    match resp.status().as_u16() {
        200 => match resp.json::<AuthenticatedUser>().await {
            Ok(user) => AuthCheck::Valid(user),
            Err(e) => AuthCheck::NetworkError(format!("invalid user response: {e}")),
        },
        401 | 403 => AuthCheck::Invalid,
        code => AuthCheck::NetworkError(format!("HTTP {code}")),
    }
}

/// Reads and validates `<secrets_dir>/<user_id>`.
pub(crate) async fn validate_account_cookie(secrets_dir: &Path, user_id: u64) -> AuthCheck {
    let Some(cookie) = read_account_cookie(secrets_dir, user_id).await else {
        return AuthCheck::Missing;
    };
    validate_cookie(&cookie).await
}

/// Redeems a single-use `roblox-player:` `gameinfo` authentication ticket for a
/// `.ROBLOSECURITY` cookie, validates it, and saves it to `<secrets_dir>/<user_id>`.
pub(crate) async fn redeem_auth_ticket(
    secrets_dir: &Path,
    ticket: &SecretString,
) -> anyhow::Result<AuthenticatedUser> {
    let client = http_client()?;
    let body = serde_json::json!({ "authenticationTicket": ticket.expose() });

    let mut resp = send_redeem_request(&client, &body, None).await?;
    if resp.status().as_u16() == 403
        && let Some(csrf) = resp
            .headers()
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned)
    {
        resp = send_redeem_request(&client, &body, Some(&csrf)).await?;
    }

    if !resp.status().is_success() {
        bail!(
            "authentication ticket redemption failed (HTTP {})",
            resp.status().as_u16()
        );
    }

    let cookie = extract_roblosecurity_from_headers(resp.headers())
        .context("redeem response did not include a .ROBLOSECURITY cookie")?;

    let user = match validate_cookie(&cookie).await {
        AuthCheck::Valid(user) => user,
        AuthCheck::Invalid | AuthCheck::Missing => {
            bail!("redeemed cookie was rejected by Roblox")
        }
        AuthCheck::NetworkError(err) => {
            bail!("couldn't verify redeemed session: {err}")
        }
    };

    write_account_cookie(secrets_dir, user.id, &cookie).await?;
    Ok(user)
}

// --- Official Roblox Quick Login ("Log in with Another Device") -----------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuickLoginCreateResponse {
    code: String,
    private_key: String,
    image_path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuickLoginStatusResponse {
    status: String,
    account_name: Option<String>,
}

/// Sends a JSON POST with automatic single-retry `x-csrf-token` handling on HTTP 403.
async fn post_json_with_csrf(
    client: &reqwest::Client,
    url: &str,
    body: &serde_json::Value,
) -> anyhow::Result<reqwest::Response> {
    let send = |csrf: Option<&str>| {
        let mut req = client
            .post(url)
            .header(CONTENT_TYPE, "application/json")
            .header(ORIGIN, "https://www.roblox.com")
            .header(REFERER, "https://www.roblox.com/")
            .json(body);
        if let Some(token) = csrf {
            req = req.header("x-csrf-token", token);
        }
        req.send()
    };

    let mut resp = send(None).await.with_context(|| format!("POST {url}"))?;
    if resp.status().as_u16() == 403
        && let Some(csrf) = resp
            .headers()
            .get("x-csrf-token")
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned)
    {
        resp = send(Some(&csrf))
            .await
            .with_context(|| format!("POST {url} (csrf retry)"))?;
    }
    Ok(resp)
}

/// Creates a new Roblox Quick Login code and fetches its official PNG QR code image.
pub(crate) async fn create_quick_login() -> anyhow::Result<QuickLoginSession> {
    let client = http_client()?;
    let resp = post_json_with_csrf(&client, QUICK_LOGIN_CREATE_URL, &serde_json::json!({})).await?;
    if !resp.status().is_success() {
        bail!(
            "quick login create failed (HTTP {})",
            resp.status().as_u16()
        );
    }
    let created: QuickLoginCreateResponse = resp
        .json()
        .await
        .context("parsing quick login create response")?;

    let qr_png = if let Some(path) = created.image_path.as_deref() {
        let qr_url = if path.starts_with("http://") || path.starts_with("https://") {
            path.to_owned()
        } else {
            format!("{QUICK_LOGIN_BASE_URL}{path}")
        };
        match client.get(&qr_url).send().await {
            Ok(r) if r.status().is_success() => r.bytes().await.ok().map(|b| b.to_vec()),
            _ => None,
        }
    } else {
        None
    };

    Ok(QuickLoginSession {
        code: created.code,
        private_key: SecretString::new(created.private_key),
        qr_png,
    })
}

/// Polls the current state of a Quick Login session.
pub(crate) async fn poll_quick_login_status(
    code: &str,
    private_key: &SecretString,
) -> anyhow::Result<QuickLoginStatus> {
    let client = http_client()?;
    let body = serde_json::json!({
        "code": code,
        "privateKey": private_key.expose(),
    });
    let resp = post_json_with_csrf(&client, QUICK_LOGIN_STATUS_URL, &body).await?;
    if !resp.status().is_success() {
        if resp.status().as_u16() == 400 || resp.status().as_u16() == 404 {
            return Ok(QuickLoginStatus::ExpiredOrCancelled);
        }
        bail!(
            "quick login status check failed (HTTP {})",
            resp.status().as_u16()
        );
    }
    let parsed: QuickLoginStatusResponse = resp
        .json()
        .await
        .context("parsing quick login status response")?;
    Ok(match parsed.status.as_str() {
        "Created" => QuickLoginStatus::Created,
        "UserLinked" => QuickLoginStatus::UserLinked {
            account_name: parsed.account_name,
        },
        "Validated" => QuickLoginStatus::Validated,
        _ => QuickLoginStatus::ExpiredOrCancelled,
    })
}

/// Exchanges a validated Quick Login `(code, privateKey)` for `.ROBLOSECURITY`, validates it,
/// and saves it to `<secrets_dir>/<user_id>`.
pub(crate) async fn redeem_quick_login(
    secrets_dir: &Path,
    code: &str,
    private_key: &SecretString,
) -> anyhow::Result<AuthenticatedUser> {
    let client = http_client()?;
    let body = serde_json::json!({
        "ctype": "AuthToken",
        "cvalue": code,
        "password": private_key.expose(),
    });
    let resp = post_json_with_csrf(&client, AUTH_V2_LOGIN_URL, &body).await?;
    if !resp.status().is_success() {
        bail!(
            "quick login redemption failed (HTTP {})",
            resp.status().as_u16()
        );
    }
    let cookie = extract_roblosecurity_from_headers(resp.headers())
        .context("quick login response did not include a .ROBLOSECURITY cookie")?;

    let user = match validate_cookie(&cookie).await {
        AuthCheck::Valid(user) => user,
        AuthCheck::Invalid | AuthCheck::Missing => {
            bail!("quick login cookie was rejected by Roblox")
        }
        AuthCheck::NetworkError(err) => {
            bail!("couldn't verify quick login session: {err}")
        }
    };

    write_account_cookie(secrets_dir, user.id, &cookie).await?;
    Ok(user)
}

/// Best-effort cancellation of an unused Quick Login session.
pub(crate) async fn cancel_quick_login(code: &str, private_key: &SecretString) {
    let Ok(client) = http_client() else {
        return;
    };
    let body = serde_json::json!({
        "code": code,
        "privateKey": private_key.expose(),
    });
    let _ = post_json_with_csrf(&client, QUICK_LOGIN_CANCEL_URL, &body).await;
}

async fn send_redeem_request(
    client: &reqwest::Client,
    body: &serde_json::Value,
    csrf: Option<&str>,
) -> anyhow::Result<reqwest::Response> {
    let mut req = client
        .post(AUTH_TICKET_REDEEM_URL)
        .header("RBXAuthenticationNegotiation", "1")
        .header(CONTENT_TYPE, "application/json")
        .header(ORIGIN, "https://www.roblox.com")
        .header(REFERER, "https://www.roblox.com/")
        .json(body);
    if let Some(token) = csrf {
        req = req.header("x-csrf-token", token);
    }
    req.send()
        .await
        .context("sending authentication ticket redeem request")
}

fn extract_roblosecurity_from_headers(
    headers: &reqwest::header::HeaderMap,
) -> Option<SecretString> {
    for val in headers.get_all(SET_COOKIE) {
        let Ok(raw) = val.to_str() else {
            continue;
        };
        if let Some(rest) = raw.strip_prefix(".ROBLOSECURITY=") {
            let token = rest.split(';').next().unwrap_or("").trim();
            if !token.is_empty() {
                return Some(SecretString::new(token));
            }
        }
    }
    None
}

/// Finds an installed Chromium-based browser on `PATH`.
pub(crate) fn find_chromium_browser() -> Option<&'static str> {
    let path_var = std::env::var_os("PATH")?;
    for &candidate in CHROMIUM_CANDIDATES {
        let name = format!("{candidate}{}", std::env::consts::EXE_SUFFIX);
        if std::env::split_paths(&path_var).any(|dir| dir.join(&name).is_file()) {
            return Some(candidate);
        }
    }
    None
}

/// RAII cleanup guard for the temporary browser profile directory.
struct TempProfileDir(PathBuf);

impl Drop for TempProfileDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Opens a dedicated Chromium app window at `roblox.com/login`, watches for `.ROBLOSECURITY`
/// via CDP (`Storage.getCookies`), validates and saves it, then closes the window and cleans up.
pub(crate) async fn run_browser_login(
    secrets_dir: &Path,
    cancel: Arc<AtomicBool>,
) -> anyhow::Result<BrowserLoginOutcome> {
    let browser = find_chromium_browser().context(
        "No Chromium-based browser found on PATH (Chrome, Chromium, Brave, Edge, or Vivaldi). \
         You can still sign in by registering Charon as the roblox-player: handler and clicking Play on roblox.com.",
    )?;

    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let profile_path =
        std::env::temp_dir().join(format!("charon-login-{}-{nonce}", std::process::id()));
    tokio::fs::create_dir_all(&profile_path)
        .await
        .with_context(|| format!("creating temp browser profile {}", profile_path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ =
            tokio::fs::set_permissions(&profile_path, std::fs::Permissions::from_mode(0o700)).await;
    }
    let _profile_guard = TempProfileDir(profile_path.clone());

    let mut child = tokio::process::Command::new(browser)
        .arg(format!("--app={LOGIN_URL}"))
        .arg("--window-size=480,700")
        .arg(format!("--user-data-dir={}", profile_path.display()))
        .arg("--remote-debugging-port=0")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-default-apps")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("launching {browser}"))?;

    let Some(ws_url) = wait_for_devtools_ws(&profile_path, &mut child, &cancel).await? else {
        let _ = child.kill().await;
        return Ok(BrowserLoginOutcome::Cancelled);
    };

    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url)
        .await
        .context("connecting to browser DevTools WebSocket")?;

    let mut req_id: u64 = 1;
    let outcome = loop {
        if cancel.load(Ordering::Relaxed) {
            break BrowserLoginOutcome::Cancelled;
        }
        if child.try_wait()?.is_some() {
            break BrowserLoginOutcome::Cancelled;
        }

        let payload = serde_json::json!({
            "id": req_id,
            "method": "Storage.getCookies"
        });
        if ws
            .send(Message::Text(payload.to_string().into()))
            .await
            .is_err()
        {
            break BrowserLoginOutcome::Cancelled;
        }

        let cookie = read_cdp_cookie_reply(&mut ws, req_id).await;
        req_id += 1;

        if let Some(cookie) = cookie
            && let AuthCheck::Valid(user) = validate_cookie(&cookie).await
        {
            write_account_cookie(secrets_dir, user.id, &cookie).await?;
            break BrowserLoginOutcome::SignedIn(user);
        }

        tokio::time::sleep(Duration::from_millis(500)).await;
    };

    let _ = ws.close(None).await;
    let _ = child.kill().await;
    let _ = child.wait().await;

    Ok(outcome)
}

async fn wait_for_devtools_ws(
    profile_path: &Path,
    child: &mut tokio::process::Child,
    cancel: &AtomicBool,
) -> anyhow::Result<Option<String>> {
    let active_port_file = profile_path.join("DevToolsActivePort");
    for _ in 0..100 {
        if cancel.load(Ordering::Relaxed) || child.try_wait()?.is_some() {
            return Ok(None);
        }
        if let Ok(content) = tokio::fs::read_to_string(&active_port_file).await {
            let mut lines = content.lines();
            if let (Some(port), Some(path)) = (lines.next(), lines.next()) {
                let port = port.trim();
                let path = path.trim();
                if !port.is_empty() && path.starts_with('/') {
                    return Ok(Some(format!("ws://127.0.0.1:{port}{path}")));
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    bail!("timed out waiting for browser DevTools port to initialize")
}

#[derive(Deserialize)]
struct CdpReply {
    id: Option<u64>,
    result: Option<CdpCookiesResult>,
}

#[derive(Deserialize)]
struct CdpCookiesResult {
    cookies: Vec<CdpCookie>,
}

#[derive(Deserialize)]
struct CdpCookie {
    name: String,
    value: String,
    domain: String,
}

async fn read_cdp_cookie_reply<S>(ws: &mut S, expected_id: u64) -> Option<SecretString>
where
    S: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    let deadline = tokio::time::sleep(Duration::from_secs(3));
    tokio::pin!(deadline);

    loop {
        tokio::select! {
            () = &mut deadline => return None,
            msg = ws.next() => {
                let Ok(msg) = msg? else {
                    return None;
                };
                let Message::Text(text) = msg else {
                    continue;
                };
                let Ok(reply) = serde_json::from_str::<CdpReply>(&text) else {
                    continue;
                };
                if reply.id != Some(expected_id) {
                    continue;
                }
                let cookies = reply.result?.cookies;
                return cookies.into_iter().find_map(|c| {
                    if c.name == ".ROBLOSECURITY"
                        && c.domain.ends_with("roblox.com")
                        && !c.value.trim().is_empty()
                    {
                        Some(SecretString::new(c.value))
                    } else {
                        None
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_string_debug_is_redacted() {
        let s = SecretString::new("super-secret-token");
        let dbg = format!("{s:?}");
        assert!(!dbg.contains("super-secret-token"));
        assert!(dbg.contains("REDACTED"));
    }

    #[test]
    fn extracts_roblosecurity_cookie_from_set_cookie_headers() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.append(SET_COOKIE, HeaderValue::from_static("other=1; Path=/"));
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static(".ROBLOSECURITY=_|WARNING:-DO-NOT-SHARE|_abc123; Domain=.roblox.com; HttpOnly; Secure"),
        );
        let extracted = extract_roblosecurity_from_headers(&headers).expect("cookie");
        assert_eq!(extracted.expose(), "_|WARNING:-DO-NOT-SHARE|_abc123");
    }
}
