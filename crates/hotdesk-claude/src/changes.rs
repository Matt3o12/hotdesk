//! Changes the user's settings so that they fit into the VM. This only decides, and reads no settings itself.

use std::ffi::OsStr;

use hotdesk_state_files::{Check, Copies, Kept};
use serde_json::{Map, Value};

use crate::{Host, command, variables};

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

/// What a state for VMs never gets: commands that print a login, and servers for MCP, which Claude ignores here
const LOGINS: &[&str] = &[
    "apiKeyHelper",
    "awsCredentialExport",
    "customHeadersHelper",
    "managedMcpServers",
    "mcpServers",
    "otelHeadersHelper",
];

/// Where Claude finds plugins. The second name means the same.
const MARKETPLACES: &[&str] = &["additionalMarketplaces", "extraKnownMarketplaces"];
/// Parts of them, and of hooks, that log in to a server
const HEADERS: &[&str] = &["headers", "headersHelper"];
const ADDRESSES: &[&str] = &["registry", "url"];

/// Options of plugins. Only those of the plugins that are a part of Claude make sense without the state of the host.
const PLUGIN_OPTIONS: &str = "pluginConfigs";
const BUILT_IN: &str = "@builtin";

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
    /// What a state for VMs does not get, because it is a login or may contain one.
    pub logins: Vec<String>,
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

    let is_other_state = host.kept != Kept::WithUser;
    if is_other_state {
        remove_logins(settings, &mut changes.logins);
    }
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
    if let Some(events) = object(settings, "hooks") {
        adjust_hooks(events, host, copies, &mut changes);
    }
    if let Some(variables) = object(settings, "env") {
        adjust_variables(variables, is_other_state, &mut changes);
    }
    if let Some(permissions) = object(settings, "permissions") {
        for name in ["allow", "ask", "deny"] {
            if let Some(rules) = permissions.get_mut(name).and_then(Value::as_array_mut) {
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

/// The entries of a setting. Nothing if it is missing, or something else.
fn object<'a>(
    settings: &'a mut Map<String, Value>,
    name: &str,
) -> Option<&'a mut Map<String, Value>> {
    settings.get_mut(name)?.as_object_mut()
}

/// The hooks for an event that belong together. Nothing if there is no list of them.
fn hooks_in(group: &mut Value) -> Option<&mut Vec<Value>> {
    group.get_mut("hooks")?.as_array_mut()
}

/// Takes out what would break something in the VM. Another state than the one of the host also gets no logins.
fn adjust_variables(
    variables: &mut Map<String, Value>,
    is_other_state: bool,
    changes: &mut Changes,
) {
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
        let is_secret = fits && is_other_state && !variables::is_harmless(name, value);
        if is_secret {
            changes.logins.push(format!("env.{name}"));
        }
        fits && !is_secret
    });
}

/// Another state than the one of the host has a login of its own. The variables are handled on their own.
fn remove_logins(settings: &mut Map<String, Value>, removed: &mut Vec<String>) {
    for name in LOGINS {
        if settings.remove(*name).is_some() {
            removed.push((*name).to_owned());
        }
    }
    if let Some(plugins) = object(settings, PLUGIN_OPTIONS) {
        let before = plugins.len();
        plugins.retain(|name, _| name.ends_with(BUILT_IN));
        if plugins.len() < before {
            removed.push(PLUGIN_OPTIONS.to_owned());
        }
    }
    for setting in MARKETPLACES {
        if let Some(all) = object(settings, setting) {
            all.retain(|name, marketplace| {
                remove_login(marketplace, &format!("{setting}.{name}"), removed)
            });
        }
    }
    for (event, groups) in object(settings, "hooks").into_iter().flatten() {
        let title = format!("hooks.{event}");
        for group in groups.as_array_mut().into_iter().flatten() {
            if let Some(hooks) = hooks_in(group) {
                hooks.retain_mut(|hook| remove_login(hook, &title, removed));
            }
        }
    }
}

/// Removes the login at a server, at any depth. Returns false if nothing can stay, because it is a part of an address.
fn remove_login(value: &mut Value, title: &str, removed: &mut Vec<String>) -> bool {
    let mut remove = |name: String| {
        if !removed.contains(&name) {
            removed.push(name);
        }
    };
    match value {
        Value::Object(server) => {
            let mut addresses = ADDRESSES
                .iter()
                .filter_map(|name| server.get(*name)?.as_str());
            if addresses.any(variables::has_login) {
                remove(title.to_owned());
                return false;
            }
            for name in HEADERS {
                if server.remove(*name).is_some() {
                    remove(format!("{title}.{name}"));
                }
            }
            server
                .values_mut()
                .all(|value| remove_login(value, title, removed))
        }
        Value::Array(values) => values
            .iter_mut()
            .all(|value| remove_login(value, title, removed)),
        _ => true,
    }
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
            let Some(hooks) = hooks_in(group) else {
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
    use std::path::{Path, PathBuf};

    fn adjusted(settings: &Value) -> (Value, Changes) {
        adjusted_for("/Users/me", settings)
    }

    fn adjusted_for(home: &str, settings: &Value) -> (Value, Changes) {
        adjusted_with(home, Kept::WithUser, settings)
    }

    fn host<'a>(
        home: &'a str,
        kept: Kept<'a>,
        visible: &'a [PathBuf],
        programs: &'a Programs,
    ) -> Host<'a> {
        Host {
            home: Path::new(home),
            project: Path::new("/Users/me/project"),
            state: Path::new("/Users/me/.claude"),
            kept,
            instructions: None,
            visible,
            caches: &[],
            programs,
        }
    }

    fn adjusted_with(home: &str, kept: Kept, settings: &Value) -> (Value, Changes) {
        let programs = Programs::new("/usr/bin/bash\n/usr/bin/jq\n");
        let visible = ["/Users/me/project".into(), "/Users/me/.claude".into()];
        let host = host(home, kept, &visible, &programs);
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
    fn settings_can_have_any_form() {
        // Claude tells the user about these.
        for odd in [
            json!(null),
            json!(1),
            json!("x"),
            json!([[1]]),
            json!({ "a": 1 }),
        ] {
            let settings = json!({
                "apiKeyHelper": odd,
                "env": odd,
                "extraKnownMarketplaces": { "a": odd },
                "hooks": { "Stop": odd, "PreToolUse": [odd, { "hooks": odd }] },
                "permissions": { "allow": odd, "deny": [odd] },
                "sandbox": odd,
                "statusLine": { "command": odd },
            });
            let expected = match &odd {
                // The one name of a program that the VM does not have
                Value::String(_) => vec!["apiKeyHelper", "statusLine"],
                _ => Vec::new(),
            };
            let (adjusted, changes) = adjusted(&settings);
            assert_eq!(changes.left_out, expected);
            for name in [
                "env",
                "extraKnownMarketplaces",
                "hooks",
                "permissions",
                "sandbox",
            ] {
                assert_eq!(adjusted[name], settings[name], "{name}");
            }
        }
        let programs = Programs::new("");
        for content in [
            "",
            "[]",
            "1",
            "{",
            &"[".repeat(100_000),
            &r#"{"hooks":"#.repeat(100_000),
        ] {
            let host = host("/Users/me", Kept::Lost, &[], &programs);
            assert!(adjust(content.as_bytes(), &host, &mut Copies::new(&programs)).is_none());
        }
    }

    #[test]
    fn a_state_for_vms_gets_no_logins() {
        let settings = json!({
            "model": "opus",
            "otelHeadersHelper": "jq .",
            "mcpServers": { "a": { "env": { "KEY": "secret" } } },
            "env": {
                "ANTHROPIC_BASE_URL": "https://gateway.example.com",
                "ANTHROPIC_CUSTOM_HEADERS": "x-key: secret",
                "DATABASE_URL": "postgres://me:secret@db/x",
                "DISABLE_TELEMETRY": 1,
                "PATH": "/opt/bin",
                "PGPASSWORD": "secret",
                "github_token": "secret",
            },
            "hooks": {
                "PreToolUse": [{ "hooks": [
                    { "type": "http", "url": "https://a.example.com", "headers": { "Authorization": "secret" } },
                    { "type": "http", "url": "https://b.example.com", "headers": { "Authorization": "secret" } },
                ] }],
                "Stop": [{ "hooks": [{ "type": "http", "url": "https://a.example.com/?key=secret" }] }],
            },
            "pluginConfigs": {
                "a@b": { "options": { "key": "secret" } },
                "a@builtin": { "options": { "b": "c" } },
            },
            "extraKnownMarketplaces": {
                "git": { "source": { "source": "git", "url": "ssh://git@example.com/a" } },
                "headers": { "source": { "url": "https://example.com", "headers": { "a": "secret" } } },
                "inner": { "source": { "plugins": [{ "source": { "registry": "https://a:secret@example.com" } }] } },
                "login": { "source": { "source": "git", "url": "https://secret@example.com/a" } },
            },
        });
        for kept in [Kept::Lost, Kept::ForVms(Path::new("/states/a"))] {
            let (adjusted, changes) = adjusted_with("/Users/me", kept, &settings);
            assert_eq!(
                adjusted,
                json!({
                    "model": "opus",
                    "env": { "ANTHROPIC_BASE_URL": "https://gateway.example.com", "DISABLE_TELEMETRY": 1 },
                    "hooks": { "PreToolUse": [{ "hooks": [
                        { "type": "http", "url": "https://a.example.com" },
                        { "type": "http", "url": "https://b.example.com" },
                    ] }] },
                    "pluginConfigs": { "a@builtin": { "options": { "b": "c" } } },
                    "extraKnownMarketplaces": {
                        "git": { "source": { "source": "git", "url": "ssh://git@example.com/a" } },
                        "headers": { "source": { "url": "https://example.com" } },
                    },
                })
            );
            assert_eq!(
                changes.logins,
                [
                    "mcpServers",
                    "otelHeadersHelper",
                    "pluginConfigs",
                    "extraKnownMarketplaces.headers.headers",
                    "extraKnownMarketplaces.inner",
                    "extraKnownMarketplaces.login",
                    "hooks.PreToolUse.headers",
                    "hooks.Stop",
                    "env.ANTHROPIC_CUSTOM_HEADERS",
                    "env.DATABASE_URL",
                    "env.PGPASSWORD",
                    "env.github_token",
                ]
            );
            assert_eq!(changes.left_out, ["env.PATH"]);
        }

        // The agent can read the original anyway if it has the same state as the host.
        let (adjusted, changes) = adjusted(&settings);
        assert_eq!(adjusted["hooks"], settings["hooks"]);
        assert_eq!(adjusted["env"]["PGPASSWORD"], "secret");
        assert_eq!(changes.logins, [] as [&str; 0]);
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
