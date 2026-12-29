//! Which environment variables Claude receives.

use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
};

use hotdesk_agent_account::{Influence, influence_on_all, is_address};
use serde_json::Value;

const PREFIXES: &[&str] = &["ANTHROPIC_", "CLAUDE_CODE_"];

/// Without these prefixes. Someone who has turned something off expects that it stays off.
const OTHERS: &[&str] = &[
    "API_TIMEOUT_MS",
    "BASH_DEFAULT_TIMEOUT_MS",
    "BASH_MAX_TIMEOUT_MS",
    "DISABLE_AUTO_COMPACT",
    "DISABLE_ERROR_REPORTING",
    "DISABLE_FEEDBACK_COMMAND",
    "DISABLE_PROMPT_CACHING",
    "DISABLE_TELEMETRY",
    "DO_NOT_TRACK",
    "ENABLE_CLAUDEAI_MCP_SERVERS",
    "MAX_MCP_OUTPUT_TOKENS",
    "MAX_THINKING_TOKENS",
    "MCP_TIMEOUT",
];

/// What follows `CLAUDE_CODE_` in variables about the session or the app that hotdesk was started
/// from. Claude Code and programs around it set them for their children. The VM's Claude would take
/// itself for a part of that session.
const SURROUNDINGS: &[&str] = &[
    "ACCOUNT_",
    "BRIDGE_",
    "CHILD_",
    "CLOUD_",
    "DAEMON_",
    "ENTRYPOINT",
    "EXECPATH",
    "HOSTED_",
    "HOST_",
    "IDE_",
    "LAUNCHED_",
    "MESSAGING_",
    "ORGANIZATION_",
    "PROVIDER_MANAGED_BY_HOST",
    "RATE_LIMIT_TIER",
    "REMOTE",
    "RUNNER_",
    "SDK_",
    "SESSIONS_",
    "SESSION_",
    "SSE_PORT",
    "STARTER_",
    "SUBSCRIPTION_TYPE",
    "TMUX_SESSION",
    "USER_DELEGATED_",
    "USER_EMAIL",
    "WEBSOCKET_",
];

/// Variables for the settings that never contain a login, besides `OTHERS`. All others could, because a login can have any
/// name. A `*` at the end stands for anything.
const HARMLESS: &[&str] = &[
    "ANTHROPIC_BEDROCK_BASE_URL",
    "ANTHROPIC_BEDROCK_REGION_PREFIX",
    "ANTHROPIC_BEDROCK_SERVICE_TIER",
    "ANTHROPIC_BETAS",
    "ANTHROPIC_CUSTOM_MODEL_OPTION*",
    "ANTHROPIC_DEFAULT_*",
    "ANTHROPIC_FOUNDRY_BASE_URL",
    "ANTHROPIC_FOUNDRY_RESOURCE",
    "ANTHROPIC_MODEL",
    "ANTHROPIC_SMALL_FAST_MODEL",
    "ANTHROPIC_SMALL_FAST_MODEL_AWS_REGION",
    "ANTHROPIC_VERTEX_BASE_URL",
    "ANTHROPIC_VERTEX_PROJECT_ID",
    "AWS_REGION",
    "BASH_MAX_OUTPUT_LENGTH",
    "CLAUDE_AUTOCOMPACT_PCT_OVERRIDE",
    "CLAUDE_AUTO_BACKGROUND_TASKS",
    "CLAUDE_BASH_MAINTAIN_PROJECT_WORKING_DIR",
    "CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD",
    "CLAUDE_CODE_ATTRIBUTION_HEADER",
    "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
    "CLAUDE_CODE_AUTO_MODE_MODEL",
    "CLAUDE_CODE_DISABLE_*",
    "CLAUDE_CODE_EFFORT_LEVEL",
    "CLAUDE_CODE_ENABLE_*",
    "CLAUDE_CODE_EXPERIMENTAL_*",
    "CLAUDE_CODE_FILE_READ_MAX_OUTPUT_TOKENS",
    "CLAUDE_CODE_FORK_SUBAGENT",
    "CLAUDE_CODE_GLOB_*",
    "CLAUDE_CODE_HIDE_CWD",
    "CLAUDE_CODE_MAX_*",
    "CLAUDE_CODE_NO_FLICKER",
    "CLAUDE_CODE_PROMPT_CACHE_TTL",
    "CLAUDE_CODE_SCROLL_SPEED",
    "CLAUDE_CODE_SKIP_*",
    "CLAUDE_CODE_SUBAGENT_*",
    "CLAUDE_CODE_SUBPROCESS_ENV_SCRUB",
    "CLAUDE_CODE_SYNTAX_HIGHLIGHT",
    "CLAUDE_CODE_USE_*",
    "CLOUD_ML_REGION",
    "DISABLE_*",
    "ENABLE_PROMPT_CACHING_*",
    "ENABLE_TOOL_SEARCH",
    "FORCE_AUTOUPDATE_PLUGINS",
    "FORCE_PROMPT_CACHING_5M",
    "MCP_CONNECT_TIMEOUT_MS",
    "MCP_TOOL_TIMEOUT",
    "NODE_EXTRA_CA_CERTS",
    "OTEL_EXPORTER_OTLP_ENDPOINT",
    "OTEL_EXPORTER_OTLP_PROTOCOL",
    "OTEL_LOGS_EXPORTER",
    "OTEL_LOG_*",
    "OTEL_METRICS_*",
    "OTEL_METRIC_EXPORT_INTERVAL",
    "OTEL_TRACES_EXPORTER",
    "SLASH_COMMAND_TOOL_CHAR_BUDGET",
    "TASK_MAX_OUTPUT_LENGTH",
    "USE_BUILTIN_RIPGREP",
    "VERTEX_REGION_*",
];

/// Set by the VM, so the user's settings must not replace them either.
const SYSTEM: &[&str] = &[
    "CLAUDE_CONFIG_DIR",
    "HOME",
    "PATH",
    "SHELL",
    "TEMP",
    "TMP",
    "TMPDIR",
];

/// Without them, programs in the VM find the proxy that is their network. Upper and lower case count.
const PROXIES: &[&str] = &["ALL_PROXY", "HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"];

/// Where Claude's API is, if not at the usual place.
const BASE_URLS: &[&str] = &["ANTHROPIC_BASE_URL"];

/// A program of the host that every command would start with.
pub const SHELL_PREFIX: &str = "CLAUDE_CODE_SHELL_PREFIX";

/// With these, Claude logs in with the credentials of a cloud provider.
const CLOUD: &[&str] = &[
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_MANTLE",
    "CLAUDE_CODE_USE_VERTEX",
];

/// What the variables with the credentials of these providers start with.
const CLOUD_LOGINS: &[&str] = &["AWS_", "AZURE_", "GOOGLE_"];

/// Whether somebody who names this variable has thought of the login at a cloud provider.
pub fn is_cloud_login(name: &str) -> bool {
    CLOUD.contains(&name) || CLOUD_LOGINS.iter().any(|start| name.starts_with(start))
}

/// Whether the variable turns on a cloud provider.
pub fn is_cloud(name: &str, value: &OsStr) -> bool {
    CLOUD.contains(&name)
        && !["", "0", "false", "no", "off"]
            .iter()
            .any(|off| value == *off)
}

/// What names a server besides [`BASE_URLS`] and the usual endings
const SERVERS: &[&str] = &[
    "ANTHROPIC_FOUNDRY_RESOURCE",
    "CLAUDE_LOCAL_OAUTH_API_BASE",
    "CLAUDE_LOCAL_OAUTH_APPS_BASE",
    "CLAUDE_LOCAL_OAUTH_CONSOLE_BASE",
    "SESSION_INGRESS_URL",
];
/// Every program for this cloud understands these. Some have the name of a service at the end.
const CLOUD_SERVER: &str = "AWS_ENDPOINT_URL";
/// Whose account pays, and sees what is said
const PROJECT: &str = "ANTHROPIC_VERTEX_PROJECT_ID";

/// What a variable can change about where conversations and logins go.
pub fn influence(name: &str, value: &str) -> Option<Influence> {
    let is_own = PREFIXES.iter().any(|prefix| name.starts_with(prefix));
    let is_server = is_base_url(name)
        || SERVERS.contains(&name)
        || name.starts_with(CLOUD_SERVER)
        || is_own && is_address(name, value);
    // A login can have any name, so it is everything of Claude that is not known to be something else.
    let is_login = name == PROJECT || is_cloud_login(name) || is_own && !is_harmless(name, value);
    if is_server {
        Some(Influence::Server)
    } else if is_login {
        Some(Influence::Login)
    } else {
        influence_on_all(name)
    }
}

/// The value of a variable in the settings. Claude also accepts numbers, `true` and `false`.
pub fn text(value: &Value) -> Option<Cow<'_, str>> {
    match value {
        Value::String(text) => Some(text.into()),
        Value::Number(_) | Value::Bool(_) => Some(value.to_string().into()),
        _ => None,
    }
}

/// Whether the variable names the place of Claude's API.
pub fn is_base_url(name: &str) -> bool {
    BASE_URLS.contains(&name)
}

/// Whether Claude would look for its API in the VM, although it is on the host.
pub fn is_local_api(name: &str, value: &str) -> bool {
    is_base_url(name) && hotdesk_agent_account::is_local(value)
}

/// Those that make sense in the VM.
pub fn forwarded(
    variables: impl Iterator<Item = (OsString, OsString)>,
) -> impl Iterator<Item = (String, OsString)> {
    variables.filter_map(|(name, value)| {
        let name = name.into_string().ok()?;
        let is_wanted = OTHERS.contains(&name.as_str())
            || PREFIXES.iter().any(|prefix| name.starts_with(prefix));
        // ssh gets the name as a part of an option.
        let is_plain = name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        (is_wanted && is_plain && fits(&name, &value)).then_some((name, value))
    })
}

/// Whether a variable of Claude means the same in the VM. Paths of the host do not: they lead to
/// programs, sockets, certificates and folders that only exist there.
fn fits(name: &str, value: &OsStr) -> bool {
    let is_about_the_host = name.strip_prefix("CLAUDE_CODE_").is_some_and(|rest| {
        rest.ends_with("_FILE_DESCRIPTOR")
            || SURROUNDINGS.iter().any(|start| rest.starts_with(start))
    });
    name != SHELL_PREFIX
        && !is_about_the_host
        && !matches!(value.as_bytes().first(), Some(b'/' | b'~'))
}

/// Whether a variable from the user's settings can stay. Unlike the environment, somebody has
/// chosen each of them for Claude, so only those go that would break something.
pub fn fits_settings(name: &str, value: &str) -> bool {
    !SYSTEM.contains(&name)
        && !PROXIES.iter().any(|proxy| name.eq_ignore_ascii_case(proxy))
        && (!PREFIXES.iter().any(|prefix| name.starts_with(prefix))
            || fits(name, OsStr::new(value)))
}

/// Whether a variable from the user's settings is known to contain no login.
pub fn is_harmless(name: &str, value: &str) -> bool {
    let is_known = is_base_url(name)
        || OTHERS.contains(&name)
        || HARMLESS.iter().any(|known| match known.strip_suffix('*') {
            Some(start) => name.starts_with(start),
            None => name == *known,
        });
    is_known && !has_login(value)
}

/// Whether an address contains a login, or could do so. The name alone in `git@example.com:a` and `ssh://git@example.com/a`
/// is none.
pub fn has_login(url: &str) -> bool {
    let (scheme, rest) = url.split_once("://").unwrap_or(("ssh", url));
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let user = host.rsplit_once('@').map(|(user, _)| user);
    url.contains('?')
        || user.is_some_and(|user| user.contains(':') || !scheme.eq_ignore_ascii_case("ssh"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_known_what_can_lead_conversations_somewhere_else() {
        use Influence::{Endpoint, Login, Server, Trust};
        for (expected, names) in [
            (
                Some(Server),
                "ANTHROPIC_BASE_URL ANTHROPIC_BEDROCK_BASE_URL ANTHROPIC_FOUNDRY_BASE_URL \
                 ANTHROPIC_FOUNDRY_RESOURCE ANTHROPIC_VERTEX_BASE_URL AWS_ENDPOINT_URL AWS_ENDPOINT_URL_STS \
                 CLAUDE_CODE_NEW_URL CLAUDE_LOCAL_OAUTH_API_BASE CLAUDE_LOCAL_OAUTH_APPS_BASE \
                 CLAUDE_LOCAL_OAUTH_CONSOLE_BASE SESSION_INGRESS_URL",
            ),
            (
                Some(Endpoint),
                "BETA_TRACING_ENDPOINT OTEL_EXPORTER_OTLP_ENDPOINT OTEL_EXPORTER_OTLP_LOGS_ENDPOINT \
                 VOICE_STREAM_BASE_URL",
            ),
            (
                Some(Login),
                "ANTHROPIC_API_KEY ANTHROPIC_AUTH_TOKEN ANTHROPIC_CUSTOM_HEADERS ANTHROPIC_VERTEX_PROJECT_ID \
                 AWS_BEARER_TOKEN_BEDROCK AWS_PROFILE CLAUDE_CODE_NEW CLAUDE_CODE_OAUTH_TOKEN",
            ),
            (Some(Trust), "NODE_EXTRA_CA_CERTS SSL_CERT_FILE"),
            (
                None,
                "ANTHROPIC_MODEL CLAUDE_CODE_MAX_OUTPUT_TOKENS DISABLE_TELEMETRY DATABASE_URL EDITOR",
            ),
        ] {
            for name in names.split(' ') {
                assert_eq!(influence(name, "1"), expected, "{name}");
            }
        }
        for name in BASE_URLS.iter().chain(CLOUD) {
            assert!(influence(name, "1").is_some(), "{name}");
        }
        assert_eq!(influence("ANTHROPIC_MODEL", "https://a"), Some(Server));
        assert_eq!(influence("OTHER", "https://a"), None);
    }

    #[test]
    fn only_what_makes_sense_in_the_vm_is_passed_on() {
        let kept = [
            ("ANTHROPIC_API_KEY", "key"),
            ("ANTHROPIC_BASE_URL", "https://example.com"),
            ("CLAUDE_CODE_OAUTH_TOKEN", "token"),
            ("CLAUDE_CODE_MAX_OUTPUT_TOKENS", "1"),
            ("CLAUDE_CODE_SESSIONEND_HOOKS_TIMEOUT_MS", "1"),
            ("DISABLE_TELEMETRY", "1"),
            ("MCP_TIMEOUT", "1"),
        ];
        let dropped = [
            ("CLAUDECODE", "1"),
            ("CLAUDE_EFFORT", "low"),
            ("CLAUDE_CODE_ENTRYPOINT", "cli"),
            ("CLAUDE_CODE_SESSION_ID", "1"),
            ("CLAUDE_CODE_CHILD_SESSION", "1"),
            ("CLAUDE_CODE_MESSAGING_TOKEN", "token"),
            ("CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR", "3"),
            ("CLAUDE_CODE_TMPDIR", "/tmp/x"),
            ("CLAUDE_CODE_SHELL_PREFIX", "wrapper"),
            ("ANTHROPIC_CONFIG_DIR", "/etc/x"),
            ("ANTHROPIC_A*", "x"),
            ("AWS_SECRET_ACCESS_KEY", "x"),
            ("PATH", "x"),
        ];
        let all = kept.iter().chain(&dropped);
        let all = all.map(|(name, value)| (name.into(), value.into()));
        let result: Vec<_> = forwarded(all).collect();
        assert_eq!(
            result,
            kept.map(|(name, value)| (name.into(), value.into()))
        );
    }

    #[test]
    fn cloud_providers_can_be_turned_off() {
        assert!(is_cloud("CLAUDE_CODE_USE_BEDROCK", OsStr::new("1")));
        assert!(!is_cloud("CLAUDE_CODE_USE_BEDROCK", OsStr::new("0")));
        assert!(!is_cloud("CLAUDE_CODE_USE_BEDROCK", OsStr::new("")));
        assert!(!is_cloud(
            "CLAUDE_CODE_USE_POWERSHELL_TOOL",
            OsStr::new("1")
        ));
    }

    #[test]
    fn an_api_on_the_host_itself_is_noticed() {
        let is_local = |url| is_local_api("ANTHROPIC_BASE_URL", url);
        for url in [
            "http://localhost:4000",
            "http://user:pass@LOCALHOST/v1",
            "https://127.0.0.2",
            "http://[::1]:4000/",
            "http://0.0.0.0:1",
            "http://api.localhost",
            "http://localhost.:4000",
        ] {
            assert!(is_local(url), "{url}");
        }
        for url in [
            "https://example.com/localhost",
            "http://localhost.example.com",
            "http://10.0.0.1:80",
            "http://[fd00::1]",
            "",
        ] {
            assert!(!is_local(url), "{url}");
        }
        assert!(!is_local_api("ANTHROPIC_MODEL", "localhost"));
    }

    #[test]
    fn settings_keep_what_does_not_break_anything() {
        assert!(fits_settings("NODE_EXTRA_CA_CERTS", "/a/b"));
        assert!(fits_settings("ANTHROPIC_MODEL", "x"));
        assert!(!fits_settings("PATH", "/a/b"));
        assert!(!fits_settings("HTTPS_PROXY", "http://proxy:3128"));
        assert!(!fits_settings("no_proxy", "*"));
        assert!(!fits_settings("CLAUDE_CODE_SHELL", "/opt/bin/zsh"));
    }

    #[test]
    fn only_known_variables_are_harmless() {
        for (name, value) in [
            ("ANTHROPIC_BASE_URL", "https://example.com/v1"),
            ("ANTHROPIC_DEFAULT_OPUS_MODEL", "x"),
            ("CLAUDE_CODE_MAX_OUTPUT_TOKENS", "1"),
            ("DISABLE_TELEMETRY", "1"),
            ("MCP_TIMEOUT", "1"),
        ] {
            assert!(is_harmless(name, value), "{name}");
        }
        for (name, value) in [
            ("ANTHROPIC_API_KEY", "x"),
            ("ANTHROPIC_BASE_URL", "https://me:secret@example.com"),
            ("ANTHROPIC_CUSTOM_HEADERS", "x"),
            ("ANTHROPIC_MODELS", "x"),
            ("CLAUDE_CODE_CLIENT_KEY_PASSPHRASE", "x"),
            ("CLAUDE_CODE_EXTRA_BODY", "{}"),
            ("CLAUDE_CODE_OAUTH_TOKEN", "x"),
            ("DATABASE_URL", "x"),
            ("DB_PASS", "x"),
            ("GITHUB_PAT", "x"),
            ("OTEL_EXPORTER_OTLP_HEADERS", "x"),
            ("PASSWORD", "x"),
            ("PGPASSWORD", "x"),
            ("TOKEN", "x"),
            ("github_token", "x"),
        ] {
            assert!(!is_harmless(name, value), "{name}");
        }
    }

    #[test]
    fn addresses_can_contain_a_login() {
        for url in [
            "https://token@example.com/a",
            "https://me:secret@example.com",
            "ssh://me:secret@example.com",
            "me:secret@example.com",
            "https://example.com/a?key=secret",
        ] {
            assert!(has_login(url), "{url}");
        }
        for url in [
            "",
            "opus",
            "https://example.com/@scope/a",
            "git@example.com:a/b.git",
            "ssh://git@example.com/a",
        ] {
            assert!(!has_login(url), "{url}");
        }
    }
}
