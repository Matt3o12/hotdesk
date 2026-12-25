//! Changes the user's settings so that they fit into the VM.

use std::ffi::OsStr;

use serde_json::{Map, Value};

use crate::{
    Host,
    command::{self, Check},
    store::Copies,
    variables,
};

/// Settings that are a command.
const COMMANDS: &[&str] = &[
    "apiKeyHelper",
    "awsAuthRefresh",
    "awsCredentialExport",
    "customHeadersHelper",
    "gcpAuthRefresh",
    "otelHeadersHelper",
    "processWrapper",
];

/// Settings with a command in them.
const COMMAND_OBJECTS: &[&str] = &["fileSuggestion", "statusLine", "subagentStatusLine"];

/// Tools whose rules contain a pattern for paths. For others, `~` is a part of the text.
const PATH_TOOLS: &[&str] = &[
    "Cd",
    "Edit",
    "Glob",
    "Grep",
    "MultiEdit",
    "NotebookEdit",
    "Read",
    "Write",
];

/// What the user should know about the changes. Only names, because commands can contain secrets.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Settings that were left out.
    pub left_out: Vec<String>,
    /// Events with a hook that cannot run, and that Claude must not ignore.
    pub blocking: Vec<String>,
    /// Events with a hook that is kept, although it may not work.
    pub unchecked: Vec<String>,
    /// The user has turned on the command sandbox, which is off in the VM. Besides its own limits, it
    /// also applies rules for files to all commands.
    pub has_sandbox: bool,
    /// Variables that turn on a cloud provider.
    pub cloud: Vec<String>,
    /// Variables with an API that only the host can reach.
    pub local_api: Vec<String>,
}

/// Returns nothing if these are no settings. Claude Code tells the user about that.
pub fn adjust(content: &[u8], host: &Host, copies: &mut Copies) -> Option<(Value, Changes)> {
    let mut value: Value = serde_json::from_slice(content).ok()?;
    let settings = value.as_object_mut()?;
    let mut changes = Changes::default();

    for name in COMMANDS {
        if let Some(command) = settings.get(*name).and_then(Value::as_str)
            && command::works(command, host, copies) == Check::Missing
        {
            settings.remove(*name);
            changes.left_out.push((*name).to_owned());
        }
    }
    for name in COMMAND_OBJECTS {
        if settings
            .get(*name)
            .is_some_and(|value| works(value, host, copies) == Check::Missing)
        {
            settings.remove(*name);
            changes.left_out.push((*name).to_owned());
        }
    }
    if let Some(events) = settings.get_mut("hooks").and_then(Value::as_object_mut) {
        adjust_hooks(events, host, copies, &mut changes);
    }
    if let Some(variables) = settings.get_mut("env").and_then(Value::as_object_mut) {
        variables.retain(|name, value| {
            let value = &*variables::text(value).unwrap_or_default();
            if variables::is_cloud(name, OsStr::new(value)) {
                changes.cloud.push(name.clone());
            }
            if variables::is_local_api(name, value) {
                changes.local_api.push(name.clone());
            }
            let fits = variables::fits_settings(name, value);
            if !fits {
                changes.left_out.push(format!("env.{name}"));
            }
            fits
        });
    }
    if let Some(permissions) = settings
        .get_mut("permissions")
        .and_then(Value::as_object_mut)
    {
        for rules in ["allow", "ask", "deny"] {
            if let Some(rules) = permissions.get_mut(rules).and_then(Value::as_array_mut) {
                adjust_rules(rules, host);
            }
        }
    }
    changes.has_sandbox = settings
        .get("sandbox")
        .and_then(|sandbox| sandbox.get("enabled"))
        == Some(&Value::Bool(true));
    Some((value, changes))
}

/// Whether the VM can run something of the type "command". Other types need no program.
fn works(value: &Value, host: &Host, copies: &mut Copies) -> Check {
    let Some(command) = value.get("command").and_then(Value::as_str) else {
        return Check::Works;
    };
    match value.get("args").and_then(Value::as_array) {
        Some(arguments) => {
            let arguments: Vec<_> = arguments.iter().filter_map(Value::as_str).collect();
            command::works_directly(command, &arguments, host, copies)
        }
        None => command::works(command, host, copies),
    }
}

/// `{"Event": [{"matcher": "...", "hooks": [{"type": "command", "command": "..."}]}]}`
fn adjust_hooks(
    events: &mut Map<String, Value>,
    host: &Host,
    copies: &mut Copies,
    changes: &mut Changes,
) {
    events.retain(|event, groups| {
        let Some(groups) = groups.as_array_mut() else {
            return true;
        };
        let mut is_left_out = false;
        let mut is_blocking = false;
        let mut is_unchecked = false;
        groups.retain_mut(|group| {
            let Some(hooks) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            hooks.retain(|hook| {
                let check = works(hook, host, copies);
                let works = check != Check::Missing;
                is_unchecked |= check == Check::Unknown;
                // Its failure is meant to stop Claude, so it stays.
                let blocks = hook.get("onFailure").and_then(Value::as_str) == Some("block");
                is_blocking |= !works && blocks;
                is_left_out |= !works && !blocks;
                works || blocks
            });
            !hooks.is_empty()
        });
        if is_left_out {
            changes.left_out.push(format!("hooks.{event}"));
        }
        if is_blocking {
            changes.blocking.push(event.clone());
        }
        if is_unchecked {
            changes.unchecked.push(event.clone());
        }
        !groups.is_empty()
    });
}

/// The home folder is another one in the VM, while the project keeps its path. So a rule such as
/// `Read(~/project/secret)` has to name the host's path as well.
fn adjust_rules(rules: &mut Vec<Value>, host: &Host) {
    // The rest of the rule is a pattern, in which some characters are special.
    let mut home = String::new();
    for c in host.home.to_string_lossy().chars() {
        if matches!(c, '*' | '?' | '[' | '\\') {
            home.push('\\');
        }
        home.push(c);
    }
    let added: Vec<_> = rules
        .iter()
        .filter_map(Value::as_str)
        .filter_map(|rule| {
            let (tool, path) = rule.split_once("(~/")?;
            PATH_TOOLS
                .contains(&tool)
                .then(|| Value::from(format!("{tool}(/{home}/{path}")))
        })
        .filter(|rule| !rules.contains(rule))
        .collect();
    rules.extend(added);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Programs;
    use serde_json::json;
    use std::path::Path;

    fn adjusted(settings: &Value) -> (Value, Changes) {
        adjusted_for("/Users/me", settings)
    }

    fn adjusted_for(home: &str, settings: &Value) -> (Value, Changes) {
        let programs = Programs::new("/usr/bin/bash\n/usr/bin/jq\n");
        let visible = ["/Users/me/project".into(), "/Users/me/.claude".into()];
        let host = Host {
            home: Path::new(home),
            project: Path::new("/Users/me/project"),
            state: Path::new("/Users/me/.claude"),
            visible: &visible,
            caches: &[],
            programs: &programs,
        };
        let content = settings.to_string();
        adjust(content.as_bytes(), &host, &mut Copies::new(&programs)).unwrap()
    }

    #[test]
    fn settings_that_fit_stay_as_they_are() {
        let settings = json!({
            "model": "opus",
            "hooks": {
                "Stop": [{ "hooks": [{ "type": "command", "command": "~/.claude/x.sh" }] }],
                "PreToolUse": [{ "matcher": "Bash", "hooks": [{ "type": "http", "url": "x" }] }],
            },
            "statusLine": { "type": "command", "command": "jq ." },
            "permissions": { "deny": ["Bash(rm *)", "Read(//etc/**)"], "defaultMode": "plan" },
            "env": { "A": "/b" },
            "sandbox": { "enabled": false, "network": { "allowedDomains": ["a"] } },
            "unknown": [1, null],
        });
        assert_eq!(adjusted(&settings), (settings, Changes::default()));
    }

    #[test]
    fn what_only_exists_on_the_host_is_left_out() {
        let hook = |command: &str| json!({ "type": "command", "command": command });
        let guard = json!({ "type": "command", "command": "guard", "onFailure": "block" });
        let direct = json!({ "type": "command", "command": "jq", "args": ["/Users/me/x"] });
        let (settings, changes) = adjusted(&json!({
            "apiKeyHelper": "security find-generic-password",
            "statusLine": hook("/opt/homebrew/bin/starship"),
            "env": { "PATH": "/opt/homebrew/bin", "A": "b", "CLAUDE_CODE_USE_VERTEX": "1" },
            "hooks": {
                "Notification": [{ "hooks": [hook("osascript")] }],
                "PreToolUse": [
                    { "matcher": "Bash", "hooks": [hook("say"), hook("jq ."), guard] },
                    { "matcher": "Read", "hooks": [direct] },
                ],
                "Stop": [{ "hooks": [hook("command -v jq")] }],
            },
        }));
        assert_eq!(
            settings,
            json!({
                "env": { "A": "b", "CLAUDE_CODE_USE_VERTEX": "1" },
                "hooks": {
                    "PreToolUse": [{ "matcher": "Bash", "hooks": [hook("jq ."), guard] }],
                    "Stop": [{ "hooks": [hook("command -v jq")] }],
                },
            })
        );
        assert_eq!(
            changes.left_out,
            [
                "apiKeyHelper",
                "statusLine",
                "hooks.Notification",
                "hooks.PreToolUse",
                "env.PATH"
            ]
        );
        assert_eq!(changes.blocking, ["PreToolUse"]);
        assert_eq!(changes.unchecked, ["Stop"]);
        assert_eq!(changes.cloud, ["CLAUDE_CODE_USE_VERTEX"]);
    }

    #[test]
    fn rules_for_the_home_folder_also_cover_the_path_of_the_host() {
        let (settings, _) = adjusted(&json!({
            "permissions": { "deny": ["Read(~/project/.env)"], "allow": ["Edit(~/x)", "Bash(~/y)"] },
        }));
        assert_eq!(
            settings,
            json!({ "permissions": {
                "deny": ["Read(~/project/.env)", "Read(//Users/me/project/.env)"],
                "allow": ["Edit(~/x)", "Bash(~/y)", "Edit(//Users/me/x)"],
            } })
        );
        let (settings, _) = adjusted_for(
            r"/a [b] c/*?\d",
            &json!({ "permissions": { "deny": ["Read(~/x*)"] } }),
        );
        assert_eq!(
            settings.pointer("/permissions/deny/1").unwrap(),
            r"Read(//a \[b] c/\*\?\\d/x*)"
        );
    }

    #[test]
    fn a_sandbox_is_noticed() {
        let sandbox = |sandbox: Value| adjusted(&json!({ "sandbox": sandbox })).1.has_sandbox;
        assert!(sandbox(json!({ "enabled": true })));
        assert!(!sandbox(json!({ "enabled": false })));
        assert!(!sandbox(json!({})));
    }
}
