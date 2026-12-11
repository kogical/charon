//! Locating, downloading and indexing the web client build.
//!
//! See `docs/webclient/files-and-endpoints.md`.

pub mod abi;
mod asmconsts;
mod fsindex;
pub mod graphics;

pub use abi::{AbiDiff, Fingerprint};
pub use asmconsts::parse_asm_consts;
pub use fsindex::{FsIndexEntry, FsIndexError, parse_fsindex};

/// Binary type the client settings API uses for the web client.
pub const BINARY_TYPE: &str = "WebClientApp";

/// Endpoint returning the current production web client version.
pub const CLIENT_VERSION_URL: &str =
    "https://clientsettings.roblox.com/v2/client-version/WebClientApp";

/// CDN base URL for a given `clientVersionUpload` (e.g. `version-aef21dbbee1e453e`).
#[must_use]
pub fn engine_base_url(client_version_upload: &str) -> String {
    format!("https://setup.rbxcdn.com/webclient/{client_version_upload}-RobloxWebClient")
}
