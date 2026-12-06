//! `roblox-player:` and `roblox:` URI parsing and Linux XDG protocol handler registration.

use anyhow::Context as _;

use crate::auth::SecretString;
use crate::paths::{APP_ID, PLAYER_APP_ID, xdg_applications_dir};
use crate::settings::parse_place;

const DESKTOP_FILENAME: &str = "com.kogical.charon.desktop";
const PLAYER_DESKTOP_FILENAME: &str = "com.kogical.charon.player.desktop";
const LEGACY_DESKTOP_FILENAME: &str = "com.kogical.charon.manager.desktop";
const SCHEMES: [&str; 2] = ["x-scheme-handler/roblox-player", "x-scheme-handler/roblox"];

/// Parsed browser launch URI (`roblox-player:1+launchmode:play+gameinfo:...` or `roblox://...`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LaunchUri {
    pub(crate) place_id: Option<u64>,
    pub(crate) auth_ticket: Option<SecretString>,
    pub(crate) launch_mode: Option<String>,
}

impl LaunchUri {
    /// Parses a `roblox-player:` or `roblox:` URI passed on the command line.
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("roblox-player:") {
            let rest = &trimmed["roblox-player:".len()..];
            let rest = rest.strip_prefix("//").unwrap_or(rest);
            Some(parse_roblox_player_payload(rest))
        } else if lower.starts_with("roblox:") {
            let decoded = percent_decode(trimmed);
            let place_id = extract_place_id(&decoded);
            Some(Self {
                place_id,
                auth_ticket: None,
                launch_mode: Some("play".into()),
            })
        } else {
            None
        }
    }
}

fn parse_roblox_player_payload(payload: &str) -> LaunchUri {
    let mut place_id: Option<u64> = None;
    let mut auth_ticket: Option<SecretString> = None;
    let mut launch_mode: Option<String> = None;

    for part in payload.split('+') {
        let Some((key, val)) = part.split_once(':') else {
            continue;
        };
        let key_lower = key.to_ascii_lowercase();
        match key_lower.as_str() {
            "launchmode" if !val.is_empty() => {
                launch_mode = Some(val.to_owned());
            }
            "gameinfo" => {
                let decoded = percent_decode(val);
                let trimmed = decoded.trim();
                if !trimmed.is_empty() && trimmed != "0" {
                    auth_ticket = Some(SecretString::new(trimmed));
                }
            }
            "placelauncherurl" => {
                let decoded = percent_decode(val);
                if let Some(id) = extract_place_id(&decoded) {
                    place_id = Some(id);
                }
            }
            "placeid" => {
                if let Ok(id) = val.trim().parse::<u64>()
                    && id > 0
                {
                    place_id = Some(id);
                }
            }
            _ => {}
        }
    }

    LaunchUri {
        place_id,
        auth_ticket,
        launch_mode,
    }
}

fn extract_place_id(url: &str) -> Option<u64> {
    if let Some(id) = parse_place(url) {
        return Some(id);
    }
    // Case-insensitive query parameter fallback (e.g. `placeid=123` or `PlaceId=123`).
    let lower = url.to_ascii_lowercase();
    let idx = lower.find("placeid=")?;
    let rest = &url[idx + "placeid=".len()..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse::<u64>().ok().filter(|&id| id > 0)
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Checks whether `com.kogical.charon.desktop` is currently registered as the default
/// handler for `x-scheme-handler/roblox-player`.
pub(crate) async fn is_protocol_registered() -> bool {
    let Ok(output) = tokio::process::Command::new("xdg-mime")
        .args(["query", "default", "x-scheme-handler/roblox-player"])
        .output()
        .await
    else {
        return false;
    };
    output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == DESKTOP_FILENAME
}

/// Installs/updates `~/.local/share/applications/com.kogical.charon.desktop` (with
/// `roblox-player:` and `roblox:` MIME types) and `com.kogical.charon.player.desktop`
/// (`NoDisplay=true`, so Wayland compositors resolve the Charon icon for the player window),
/// cleans up any legacy `com.kogical.charon.manager.desktop`, and registers `com.kogical.charon.desktop`
/// as the default handler via `xdg-mime`.
pub(crate) async fn register_protocol_handler() -> anyhow::Result<()> {
    let exe = std::env::current_exe().context("resolving charon executable path")?;
    let player_exe = exe.with_file_name(format!("charon-player{}", std::env::consts::EXE_SUFFIX));
    let player_exec_str = if player_exe.is_file() {
        player_exe.to_string_lossy().into_owned()
    } else {
        "charon-player".to_owned()
    };

    let apps_dir = xdg_applications_dir();
    tokio::fs::create_dir_all(&apps_dir)
        .await
        .with_context(|| format!("creating {}", apps_dir.display()))?;

    let desktop_path = apps_dir.join(DESKTOP_FILENAME);
    let exec_line = escape_desktop_exec(&exe.to_string_lossy());
    let contents = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Charon\n\
         Comment=Run Roblox's official web client natively\n\
         Exec={exec_line} %u\n\
         Icon={APP_ID}\n\
         Terminal=false\n\
         Categories=Game;\n\
         StartupNotify=false\n\
         StartupWMClass={APP_ID}\n\
         MimeType=x-scheme-handler/roblox-player;x-scheme-handler/roblox;\n"
    );
    tokio::fs::write(&desktop_path, contents)
        .await
        .with_context(|| format!("writing {}", desktop_path.display()))?;

    let player_desktop_path = apps_dir.join(PLAYER_DESKTOP_FILENAME);
    let player_exec_line = escape_desktop_exec(&player_exec_str);
    let player_contents = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Charon Player\n\
         Comment=Charon game window\n\
         Exec={player_exec_line}\n\
         Icon={APP_ID}\n\
         NoDisplay=true\n\
         Terminal=false\n\
         Categories=Game;\n\
         StartupNotify=false\n\
         StartupWMClass={PLAYER_APP_ID}\n"
    );
    tokio::fs::write(&player_desktop_path, player_contents)
        .await
        .with_context(|| format!("writing {}", player_desktop_path.display()))?;

    // Clean up legacy desktop entry from before the `com.kogical.charon` rename.
    let _ = tokio::fs::remove_file(apps_dir.join(LEGACY_DESKTOP_FILENAME)).await;

    for scheme in SCHEMES {
        let status = tokio::process::Command::new("xdg-mime")
            .args(["default", DESKTOP_FILENAME, scheme])
            .status()
            .await
            .with_context(|| format!("running xdg-mime for {scheme}"))?;
        if !status.success() {
            anyhow::bail!("xdg-mime failed for {scheme}");
        }
    }

    // Best-effort refresh of the desktop MIME database.
    let _ = tokio::process::Command::new("update-desktop-database")
        .arg(&apps_dir)
        .status()
        .await;

    Ok(())
}

fn escape_desktop_exec(path: &str) -> String {
    if path.contains([' ', '\t', '"', '\'', '\\']) {
        let escaped = path.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    } else {
        path.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_roblox_player_uri_with_ticket_and_encoded_place_launcher() {
        let uri = "roblox-player:1+launchmode:play+gameinfo:TICKET_ABC_123+launchtime:1733480000000+placelauncherurl:https%3A%2F%2Fwww.roblox.com%2FGame%2FPlaceLauncher.ashx%3Frequest%3DRequestGame%26browserTrackerId%3D999%26placeId%3D2551991523%26isPlayTogetherGame%3Dfalse+browsertrackerid:999";
        let parsed = LaunchUri::parse(uri).expect("should parse");
        assert_eq!(parsed.launch_mode.as_deref(), Some("play"));
        assert_eq!(parsed.place_id, Some(2_551_991_523));
        assert_eq!(
            parsed.auth_ticket.as_ref().map(SecretString::expose),
            Some("TICKET_ABC_123")
        );
    }

    #[test]
    fn ignores_zero_gameinfo_ticket() {
        let uri = "roblox-player:1+launchmode:play+gameinfo:0+placelauncherurl:https%3A%2F%2Fwww.roblox.com%2FGame%2FPlaceLauncher.ashx%3FplaceId%3D12345";
        let parsed = LaunchUri::parse(uri).expect("should parse");
        assert_eq!(parsed.place_id, Some(12345));
        assert!(parsed.auth_ticket.is_none());
    }

    #[test]
    fn parses_roblox_scheme_uri() {
        let parsed = LaunchUri::parse("roblox://experiences/start?placeId=4924922222")
            .expect("should parse");
        assert_eq!(parsed.place_id, Some(4_924_922_222));
        assert!(parsed.auth_ticket.is_none());
    }

    #[test]
    fn rejects_unrelated_args() {
        assert!(LaunchUri::parse("--settings=launch").is_none());
        assert!(LaunchUri::parse("https://www.roblox.com/games/123").is_none());
    }
}
