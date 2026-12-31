//! Reads Antigravity's settings, and whether it has a login.

use std::path::Path;

use anyhow::Result;
use hotdesk_state_files::{Content, Copies, read_managed};
use serde_json::{Map, Value};

use crate::{CLI, SETTINGS};

/// More than anybody writes by hand.
pub const MAX_SETTINGS: u64 = 2 << 20;

/// A login that Antigravity has stored without a keyring, as it does in a VM
const TOKEN: &str = "antigravity-oauth-token";
const MAX_TOKEN: u64 = 1 << 20;

/// Decides which login Antigravity needs.
pub const PROVIDER: &str = "modelProvider";

/// Which login the settings ask for
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    /// That of a Google account, or of an organization
    #[default]
    Usual,
    /// A key for the Gemini API
    Key,
    /// hotdesk has not read the settings.
    Unknown,
}

/// Reads the settings. Nothing if hotdesk must not do that. Never fails because of what an agent has written there.
pub fn read(state: &Path, copies: &Copies) -> Result<Option<Map<String, Value>>> {
    let folder = state.join(CLI);
    if folder.is_symlink() {
        return Ok(None);
    }
    let (content, _) = read_managed(&folder.join(SETTINGS), MAX_SETTINGS, copies)?;
    Ok(match content {
        Content::File(content) => Some(parsed(&content)),
        Content::Missing => Some(Map::new()),
        Content::TooLarge | Content::Link => None,
    })
}

/// Antigravity ignores settings that are no JSON.
pub fn parsed(content: &[u8]) -> Map<String, Value> {
    serde_json::from_slice(without_mark(content)).unwrap_or_default()
}

/// Which login the settings ask for
pub fn provider_in(settings: &Map<String, Value>) -> Provider {
    match settings.get(PROVIDER) {
        Some(Value::String(name)) if name == "gemini" => Provider::Key,
        _ => Provider::Usual,
    }
}

/// Antigravity accepts a mark at the start that some editors write.
fn without_mark(content: &[u8]) -> &[u8] {
    content.strip_prefix(b"\xef\xbb\xbf").unwrap_or(content)
}

/// Whether the state contains a login
pub fn has_token(state: &Path) -> bool {
    let folder = state.join(CLI);
    let content = hotdesk_state_files::read(&folder.join(TOKEN), MAX_TOKEN);
    !folder.is_symlink() && matches!(content, Ok(Content::File(content)) if !content.is_empty())
}
