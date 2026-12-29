//! Which environment variables Antigravity receives.

use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
};

use hotdesk_agent_account::{Influence, influence_on_all, is_address};

/// Switches off the updater of Antigravity. The next session would not keep an update.
pub const NO_UPDATES: &str = "AGY_CLI_DISABLE_AUTO_UPDATE";

/// Only counts if the settings say so.
pub const KEY: &str = "GEMINI_API_KEY";
/// Where the Gemini API is, if not at the usual place. Only counts together with the key.
pub const BASE_URL: &str = "GOOGLE_GEMINI_BASE_URL";
/// The server of an organization, which replaces all others
pub const GATEWAY_URL: &str = "AGY_LLM_GATEWAY_URL";

/// With this, Antigravity logs in with the credentials of Google Cloud, which are in another file.
pub const CLOUD: &str = "AGY_ADC_AUTH";
/// What variables about these credentials start with
const CLOUD_LOGIN: &str = "GOOGLE_";

const PREFIX: &str = "AGY_";
const OTHERS: &[&str] = &[KEY, BASE_URL];

/// Antigravity sets these for its children or itself. They are about the session that hotdesk was started from. So are
/// all that start with `ANTIGRAVITY_`.
const SURROUNDINGS: &[&str] = &[
    "AGY_CLI_CDE_AUTH_ACTION",
    "AGY_CLI_SWARM_BEE",
    "AGY_CLI_TOKEN_SEEDED",
    "AGY_DEV_UI_URL",
    "AGY_ERROR",
];

/// Whether somebody who names this variable has thought of the login at Google Cloud.
pub fn is_cloud_login(name: &str) -> bool {
    name == CLOUD || name.starts_with(CLOUD_LOGIN) && name != BASE_URL
}

/// What names of variables about logins and certificates contain. Antigravity has no list of all its variables.
const LOGIN_WORDS: &[&str] = &[
    "ACCOUNT",
    "AUTH",
    "CREDENTIAL",
    "HEADER",
    "KEY",
    "PROJECT",
    "SECRET",
    "TOKEN",
];
const CERTIFICATE: &str = "CERT";

/// What a variable can change about where conversations and logins go.
pub fn influence(name: &str, value: &str) -> Option<Influence> {
    let is_own = OTHERS.contains(&name) || name.starts_with(PREFIX);
    let is_login = LOGIN_WORDS.iter().any(|word| name.contains(word));
    if is_own && is_address(name, value) {
        Some(Influence::Server)
    } else if is_cloud_login(name) || is_own && is_login {
        Some(Influence::Login)
    } else if is_own && name.contains(CERTIFICATE) {
        Some(Influence::Trust)
    } else {
        influence_on_all(name)
    }
}

/// Whether the value of a variable switches something on.
pub fn is_on(value: &OsStr) -> bool {
    !["", "0", "false", "no", "off"]
        .iter()
        .any(|off| value.eq_ignore_ascii_case(off))
}

/// Those that make sense in the VM. Paths of the host do not: they lead to files that only exist there.
pub fn forwarded(
    variables: impl Iterator<Item = (OsString, OsString)>,
) -> impl Iterator<Item = (String, OsString)> {
    variables.filter_map(|(name, value)| {
        let name = name.into_string().ok()?;
        let is_wanted = OTHERS.contains(&name.as_str()) || name.starts_with(PREFIX);
        // ssh gets the name as a part of an option.
        let is_plain = name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        let fits = name != NO_UPDATES
            // An empty key is the same as none, but it would replace that of a dev shell.
            && (name != KEY || !value.is_empty())
            && !SURROUNDINGS.contains(&name.as_str())
            && !matches!(value.as_bytes().first(), Some(b'/' | b'~'));
        (is_wanted && is_plain && fits).then_some((name, value))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_makes_sense_in_the_vm_is_passed_on() {
        let kept = [
            ("GEMINI_API_KEY", "key"),
            ("GOOGLE_GEMINI_BASE_URL", "https://example.com"),
            ("AGY_CLI_HIDE_LOGO", "1"),
            ("AGY_LLM_GATEWAY_URL", "https://example.com"),
        ];
        let dropped = [
            ("AGY_CLI_DISABLE_AUTO_UPDATE", "false"),
            ("AGY_CLI_TOKEN_SEEDED", "1"),
            ("AGY_LLM_GATEWAY_CA_CERT", "/etc/x"),
            ("AGY_CA_CERT", "~/x"),
            ("AGY_A*", "x"),
            ("GEMINI_API_KEY", ""),
            ("ANTIGRAVITY_AGENT", "1"),
            ("ANTIGRAVITY_CSRF_TOKEN", "x"),
            ("GEMINI_CLI", "1"),
            ("GOOGLE_APPLICATION_CREDENTIALS", "x"),
            ("GOOGLE_API_KEY", "x"),
            ("ANTHROPIC_API_KEY", "x"),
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
    fn it_is_known_what_can_lead_conversations_somewhere_else() {
        use Influence::{Endpoint, Login, Server, Trust};
        for (name, expected) in [
            (BASE_URL, Some(Server)),
            (GATEWAY_URL, Some(Server)),
            ("OTEL_EXPORTER_OTLP_ENDPOINT", Some(Endpoint)),
            (KEY, Some(Login)),
            (CLOUD, Some(Login)),
            ("AGY_LLM_GATEWAY_API_KEY", Some(Login)),
            ("GOOGLE_APPLICATION_CREDENTIALS", Some(Login)),
            ("GOOGLE_CLOUD_PROJECT", Some(Login)),
            ("AGY_CA_CERT", Some(Trust)),
            ("AGY_LLM_GATEWAY_CA_CERT", Some(Trust)),
            ("SSL_CERT_FILE", Some(Trust)),
            ("AGY_CLI_HIDE_LOGO", None),
            ("API_KEY", None),
            ("DATABASE_URL", None),
        ] {
            assert_eq!(influence(name, "1"), expected, "{name}");
        }
        assert_eq!(influence("AGY_NEW", "https://a"), Some(Server));
    }

    #[test]
    fn the_address_of_the_api_is_no_login() {
        assert!(is_cloud_login("AGY_ADC_AUTH"));
        assert!(is_cloud_login("GOOGLE_CLOUD_PROJECT"));
        assert!(!is_cloud_login("GOOGLE_GEMINI_BASE_URL"));
        assert!(!is_cloud_login("GEMINI_API_KEY"));
    }

    #[test]
    fn switches_can_be_off() {
        for (value, expected) in [("1", true), ("true", true), ("", false), ("False", false)] {
            assert_eq!(is_on(OsStr::new(value)), expected, "{value}");
        }
    }
}
