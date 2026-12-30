//! The first version of Antigravity's settings for a state that only VMs use.

use std::path::Path;

use hotdesk_state_files::{Copies, Programs, preferences, read_plain};
use serde_json::{Map, Value};

use crate::{CLI, MAX_SETTINGS, SETTINGS};

/// Everything else stays on the host: which folders are trusted, the project of a login, and the password of a proxy.
/// Commands for the status line may not exist in the VM.
const PREFERENCES: &[&str] = &[
    MODE,
    "allowNonWorkspaceAccess",
    "altScreenMode",
    "artifactReviewPolicy",
    "clearScrollbackOnResize",
    "colorScheme",
    "copyOnSelect",
    "darkColorScheme",
    "editorMode",
    SANDBOX,
    "hideActiveItems",
    "historySize",
    "lightColorScheme",
    "model",
    "notifications",
    "pickerGrouping",
    "queuedMessages",
    "runningLightSpeed",
    "showFeedbackSurvey",
    "showThinking",
    "showTips",
    "toolPermission",
    "useTerminalCursor",
    "verbosity",
    "vimInsertFirst",
];

/// Which mode Antigravity starts in
pub const MODE: &str = "agentMode";
/// Whether commands run in Antigravity's own sandbox in every mode
pub const SANDBOX: &str = "enableTerminalSandbox";

/// Decides which login Antigravity needs.
pub const PROVIDER: &str = "modelProvider";

/// Limits for tools are lists of rules.
pub const PERMISSIONS: &str = "permissions";
pub const ALLOW: &str = "allow";
const LISTS: [&str; 3] = [ALLOW, "ask", "deny"];

/// The user's preferences from the folder on the host. `has_key` is whether the session gets a key for the Gemini API.
/// Without one, Antigravity would not start with settings that ask for it, and nobody could log in.
pub fn first(host: &Path, has_key: bool) -> Vec<u8> {
    let programs = Programs::new("");
    let name = Path::new(CLI).join(SETTINGS);
    let content = read_plain(host, &name, MAX_SETTINGS, &Copies::new(&programs));
    let content = content.unwrap_or_default();
    let Ok(Value::Object(all)) = serde_json::from_slice(super::without_mark(&content)) else {
        return b"{}".into();
    };
    let mut kept = preferences(&all, PREFERENCES);
    if has_key {
        kept.extend(preferences(&all, &[PROVIDER]));
    }
    if let Some(Value::Object(permissions)) = all.get(PERMISSIONS) {
        let lists = LISTS.into_iter().filter_map(|name| {
            let list = permissions.get(name)?.as_array()?;
            let rules = list.iter().filter(|rule| rule.is_string()).cloned();
            Some((name.to_owned(), rules.collect::<Vec<_>>().into()))
        });
        let lists: Map<_, _> = lists.collect();
        kept.insert(PERMISSIONS.to_owned(), lists.into());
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
        let host = fs::canonicalize(folder.path()).unwrap();
        let first =
            |has_key| -> Value { serde_json::from_slice(&super::first(&host, has_key)).unwrap() };
        assert_eq!(first(true), json!({}));
        let content = json!({
            "colorScheme": "dark",
            "historySize": 5,
            "modelProvider": "gemini",
            "permissions": { "deny": ["command(rm)", { "a": "secret" }], "other": "secret" },
            "trustedWorkspaces": ["/secret"],
            "sandboxProxy": { "password": "secret" },
            "gcp": { "project": "secret" },
            "showTips": { "a": "secret" },
            "somethingNew": "secret",
        });
        let file = host.join(CLI).join(SETTINGS);
        fs::create_dir(host.join(CLI)).unwrap();
        fs::write(&file, format!("\u{feff}{content}")).unwrap();
        let mut expected = json!({
            "colorScheme": "dark",
            "historySize": 5,
            "permissions": { "deny": ["command(rm)"] },
        });
        assert_eq!(first(false), expected);
        expected["modelProvider"] = "gemini".into();
        assert_eq!(first(true), expected);

        fs::rename(&file, host.join("other")).unwrap();
        symlink(host.join("other"), &file).unwrap();
        assert_eq!(first(true), json!({}));
    }
}
