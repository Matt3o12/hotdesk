//! Which environment variables Claude receives.

use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    net::IpAddr,
    os::unix::ffi::OsStrExt,
};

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
    is_base_url(name) && is_local(value)
}

/// The parts of a URL that say which server it means. The port is empty if there is none.
pub fn host_and_port(url: &str) -> (&str, &str) {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let address = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let address = address.rsplit('@').next().unwrap_or_default();
    let (host, rest) = match address.strip_prefix('[') {
        Some(address) => address.split_once(']').unwrap_or((address, "")),
        None => address.split_at(address.find(':').unwrap_or(address.len())),
    };
    (host, rest.strip_prefix(':').unwrap_or(rest))
}

/// Whether a URL leads to the computer itself.
fn is_local(url: &str) -> bool {
    let host = host_and_port(url).0.to_ascii_lowercase();
    // A full name can end with a dot.
    let host = host.strip_suffix('.').unwrap_or(&host);
    match host.parse::<IpAddr>() {
        Ok(address) => address.is_loopback() || address.is_unspecified(),
        Err(_) => host == "localhost" || host.ends_with(".localhost"),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
