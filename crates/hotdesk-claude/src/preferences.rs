//! The first version of Claude's own file for a state that only VMs use.

use std::path::Path;

use hotdesk_state_files::{Content, read};
use serde_json::{Map, Value};

use crate::State;

/// How Claude looks and behaves in the terminal. Everything else stays on the host, because the file also contains
/// logins, answers, and what Claude knows about projects. Servers for MCP can contain keys.
const PREFERENCES: &[&str] = &[
    "autoCompactEnabled",
    "copyFullResponse",
    "copyOnSelect",
    "defaultToAgentsView",
    "diffTool",
    "editorMode",
    "externalEditorContext",
    "fileCheckpointingEnabled",
    "leftArrowOpensAgents",
    "prStatusFooterEnabled",
    "preferredNotifChannel",
    "respectGitignore",
    "showNotificationPreviews",
    "showTurnDuration",
    "terminalProgressBarEnabled",
    "theme",
    "todoFeatureEnabled",
    "verbose",
];

/// Claude keeps a lot there. Without a limit, an agent could fill the memory of the host.
const MAX_FILE: u64 = 64 << 20;

/// The user's preferences from the host. `has_login` is whether the session gets a login in another way. Claude asks
/// for one otherwise, together with its other first questions.
pub fn first(state: &State, home: &Path, has_login: bool) -> Vec<u8> {
    let content = match read(&state.own_file(home), MAX_FILE) {
        Ok(Content::File(content)) => content,
        _ => Vec::new(),
    };
    let mut kept = match serde_json::from_slice(&content) {
        Ok(Value::Object(all)) => hotdesk_state_files::preferences(&all, PREFERENCES),
        _ => Map::new(),
    };
    if has_login {
        kept.insert("hasCompletedOnboarding".to_owned(), true.into());
    }
    Value::from(kept).to_string().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn only_known_preferences_are_copied() {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path();
        let state = State::locate(home, None, false).unwrap();
        let first = |has_login| -> Value {
            serde_json::from_slice(&super::first(&state, home, has_login)).unwrap()
        };
        assert_eq!(first(false), json!({}));
        let content = json!({
            "theme": "light",
            "verbose": true,
            "editorMode": { "key": "sk-secret" },
            "oauthAccount": { "emailAddress": "me" },
            "primaryApiKey": "sk-secret",
            "customApiKeyResponses": { "approved": ["secret"] },
            "mcpServers": { "a": { "env": { "KEY": "secret" } } },
            "projects": { "/a": { "hasTrustDialogAccepted": true } },
            "hasCompletedOnboarding": true,
            "userID": "me",
            "somethingNew": "unknown",
        });
        let file = home.join(".claude.json");
        fs::write(&file, content.to_string()).unwrap();
        assert_eq!(first(false), json!({ "theme": "light", "verbose": true }));
        assert_eq!(first(true)["hasCompletedOnboarding"], json!(true));

        fs::rename(&file, home.join("other")).unwrap();
        symlink(home.join("other"), &file).unwrap();
        assert_eq!(first(false), json!({}));
    }
}
