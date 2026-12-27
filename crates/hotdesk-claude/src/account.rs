//! What is known about Claude's login and its server before a session.

use std::{ffi::OsString, path::Path};

use hotdesk_agent_account::{Account, Address, Api};
use hotdesk_state_files::{Content, read};
use serde_json::Value;

use crate::{Section, TOKEN, variables};

/// Logins in the environment
const LOGINS: &[&str] = &[TOKEN, "ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"];

/// Of a file with a login. Claude also keeps other things there.
const MAX_FILE: u64 = 64 << 20;

/// A command that prints a login. Settings only contain it if the VM has the program.
const HELPER: &str = "apiKeyHelper";

/// The server that Claude uses if nothing names another one
pub fn usual_address() -> Address {
    Address {
        host: "api.anthropic.com".to_owned(),
        port: 443,
    }
}

impl Section {
    /// `variables` are all of the session. Nothing if the settings are not known, because they can decide about
    /// everything here.
    pub fn account(&self, variables: &[(String, OsString)]) -> Option<Account> {
        if self.has_unknown_settings {
            return None;
        }
        let settings = self.settings.as_ref();
        let of_settings = settings.and_then(|settings| settings.get("env")?.as_object());
        let of_settings = of_settings.into_iter().flatten();
        let of_settings = of_settings.filter_map(|(name, value)| {
            Some((name.as_str(), OsString::from(&*variables::text(value)?)))
        });
        // Claude replaces those of the session with those in its settings.
        let mut all: Vec<(&str, OsString)> = of_settings.collect();
        for (name, value) in variables {
            if !all.iter().any(|(other, _)| other == name) {
                all.push((name, value.clone()));
            }
        }
        all.retain(|(_, value)| !value.is_empty());

        let has_helper = settings.is_some_and(|settings| {
            let helper = settings.get(HELPER).and_then(Value::as_str);
            helper.is_some_and(|helper| !helper.is_empty())
        });
        let url = all.iter().find(|(name, _)| variables::is_base_url(name));
        let url = url.map(|(name, value)| (name, value.to_string_lossy()));
        Some(Account {
            has_login: self.logins.iter().any(|(file, key)| contains(file, key))
                || has_helper
                || all.iter().any(|(name, _)| LOGINS.contains(name)),
            api: if all
                .iter()
                .any(|(name, value)| variables::is_cloud(name, value))
            {
                Api::Cloud
            } else {
                match url {
                    None => Api::Usual,
                    Some((name, url)) if variables::is_local_api(name, &url) => Api::InVm,
                    Some((_, url)) => Api::from_url(&url),
                }
            },
        })
    }
}

/// Whether the file has something at this key. An agent could have written the file, so links do not count, and nothing
/// else about it is of interest.
fn contains(file: &Path, key: &str) -> bool {
    let Ok(Content::File(content)) = read(file, MAX_FILE) else {
        return false;
    };
    let content: Option<Value> = serde_json::from_slice(&content).ok();
    match content.as_ref().and_then(|content| content.get(key)) {
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Object(entries)) => !entries.is_empty(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, os::unix::fs::symlink};

    fn account(settings: Option<Value>, variables: &[(&str, &str)]) -> Account {
        let section = Section {
            settings,
            ..Section::default()
        };
        let variables = variables.iter();
        let variables = variables.map(|(name, value)| ((*name).to_owned(), value.into()));
        section.account(&variables.collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn a_login_can_be_in_several_places() {
        assert!(!account(None, &[("ANTHROPIC_MODEL", "x"), (TOKEN, "")]).has_login);
        for name in LOGINS {
            assert!(account(None, &[(name, "x")]).has_login);
            let settings = json!({ "env": { *name: "x" } });
            assert!(account(Some(settings), &[]).has_login);
            // Claude takes this for no login.
            let settings = json!({ "env": { *name: "" } });
            assert!(!account(Some(settings), &[(name, "x")]).has_login);
        }
        assert!(account(Some(json!({ "apiKeyHelper": "x" })), &[]).has_login);
    }

    #[test]
    fn a_file_only_counts_with_a_login_in_it() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("file");
        assert!(!contains(&file, "key"));
        for (content, expected) in [
            ("", false),
            ("{", false),
            ("[]", false),
            (r#"{"mcpOAuth": {"a": 1}}"#, false),
            (r#"{"key": null}"#, false),
            (r#"{"key": ""}"#, false),
            (r#"{"key": {}}"#, false),
            (r#"{"key": "sk"}"#, true),
            (r#"{"key": {"accessToken": "sk"}}"#, true),
        ] {
            fs::write(&file, content).unwrap();
            assert_eq!(contains(&file, "key"), expected, "{content}");
        }
        let link = folder.path().join("link");
        symlink(&file, &link).unwrap();
        assert!(!contains(&link, "key"));
    }

    #[test]
    fn numbers_and_booleans_are_text() {
        let api = |value| {
            let settings = json!({ "env": { "CLAUDE_CODE_USE_BEDROCK": value } });
            account(Some(settings), &[]).api
        };
        for value in [json!(1), json!(true), json!("1")] {
            assert_eq!(api(value), Api::Cloud);
        }
        for value in [json!(0), json!(false), json!(null)] {
            assert_eq!(api(value), Api::Usual);
        }
    }

    #[test]
    fn the_settings_decide_about_the_server() {
        let name = "ANTHROPIC_BASE_URL";
        let at = |url| Api::At(Address::from_url(url).unwrap());
        assert_eq!(account(None, &[]).api, Api::Usual);
        assert_eq!(account(None, &[(name, "")]).api, Api::Usual);
        assert_eq!(account(None, &[(name, "http://a")]).api, at("http://a"));
        let settings = |url| Some(json!({ "env": { name: url } }));
        let variables = [(name, "http://a")];
        assert_eq!(
            account(settings("http://b"), &variables).api,
            at("http://b")
        );
        let local = account(settings("http://localhost:1"), &variables);
        assert_eq!(local.api, Api::InVm);
        assert_eq!(account(settings("sk-x"), &variables).api, Api::Unusable);
        let cloud = [variables[0], ("CLAUDE_CODE_USE_VERTEX", "1")];
        assert_eq!(account(None, &cloud).api, Api::Cloud);
    }
}
