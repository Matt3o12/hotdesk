//! Which environment variables a session gets because the user wants it.
//!
//! An entry with an exact name wins over everything: over patterns, and over what other parts of hotdesk set
//! or pass on. A pattern only adds what nobody else decides about.

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use hotdesk_config::{Entries, Switch, Variable};
use hotdesk_rules::Rule;

/// Cannot be changed, because the session depends on them. ssh receives variables in its own environment on the
/// host, so this also has those that mean something to ssh or to the programs that it starts.
const RESERVED: &[&str] = &[
    // The user and the shell in the VM
    "HOME",
    "LOGNAME",
    "OLDPWD",
    "PATH",
    "PWD",
    "SHELL",
    "SHLVL",
    "USER",
    "_",
    // Folders that are other ones in the VM
    "TEMP",
    "TMP",
    "TMPDIR",
    // The network of the VM
    "ALL_PROXY",
    "HTTPS_PROXY",
    "HTTP_PROXY",
    "NO_PROXY",
    "all_proxy",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    // Programs on the way
    "BASHOPTS",
    "DYLD_*",
    "LD_*",
    "OPENSSL_CONF",
    "OPENSSL_ENGINES",
    "OPENSSL_MODULES",
    "SHELLOPTS",
    "SSH_*",
    "HOTDESK_*",
];

/// Longer than any secret. Linux does not start a program with a variable of this size.
pub const MAX_SIZE: u64 = (128 << 10) - 1;

/// Variables that other parts of hotdesk decide about. Each is a name or a pattern.
#[derive(Debug, Clone, Copy, Default)]
pub struct Claims<'a> {
    /// Nobody else can set them.
    pub reserved: &'a [&'a [&'a str]],
    /// A pattern of the user does not apply to them.
    pub decided: &'a [&'a [&'a str]],
}

/// What the user wants, before anything is read.
#[derive(Debug)]
pub struct Wanted<'a> {
    claims: Claims<'a>,
    exact: BTreeMap<&'a str, (&'a Switch<Variable>, String)>,
    /// Whether variables that match are passed on.
    patterns: Vec<(&'a str, bool)>,
}

/// The variables for one session. This can contain secrets.
pub struct Found {
    exact: Vec<(String, OsString)>,
    matching: Vec<(String, OsString)>,
    off: Vec<String>,
    /// The environment of the host as the user wants others to see it: with the variables that have an exact
    /// name, and without those that are switched off.
    pub environment: Vec<(OsString, OsString)>,
}

impl<'a> Wanted<'a> {
    /// Fails if a variable cannot be set.
    pub fn new(entries: &'a Entries<Variable>, claims: Claims<'a>) -> Result<Self> {
        let mut wanted = Self {
            claims,
            exact: BTreeMap::new(),
            patterns: Vec::new(),
        };
        for (name, setting) in &entries.0 {
            let origin = format!(
                "the variable '{name}' in the configuration in {}",
                setting.source
            );
            if name.contains('*') {
                ensure!(
                    is_plain(&name.replace('*', "_")),
                    "{origin} has an unusual name"
                );
                let is_passed_on = match &setting.value {
                    Switch(None) => false,
                    Switch(Some(Variable::Forward)) => true,
                    Switch(Some(_)) => {
                        anyhow::bail!("{origin} has no single name, so it can only be passed on")
                    }
                };
                wanted.patterns.push((name, is_passed_on));
            } else {
                ensure!(is_plain(name), "{origin} has an unusual name");
                ensure!(
                    !wanted.is_reserved(name),
                    "{origin} cannot be changed, because the session depends on it"
                );
                wanted.exact.insert(name, (&setting.value, origin));
            }
        }
        Ok(wanted)
    }

    fn is_reserved(&self, name: &str) -> bool {
        matches_any(&[RESERVED], name) || matches_any(self.claims.reserved, name)
    }

    /// The files with values, each with a description for messages.
    pub fn files(&self) -> impl Iterator<Item = (&Path, &str)> {
        self.exact
            .values()
            .filter_map(|(value, origin)| match value {
                Switch(Some(Variable::File(path))) => Some((path.as_path(), origin.as_str())),
                _ => None,
            })
    }

    /// Reads all values. `host` is the environment of the host.
    pub fn find(
        &self,
        host: impl Iterator<Item = (OsString, OsString)>,
        read: &dyn Fn(&Path) -> Result<Vec<u8>>,
    ) -> Result<Found> {
        let mut host: Vec<_> = host.collect();
        let mut exact = Vec::new();
        let mut off = Vec::new();
        for (name, (value, origin)) in &self.exact {
            let value = match value {
                Switch(None) => {
                    off.push((*name).to_owned());
                    continue;
                }
                Switch(Some(Variable::Value(value))) => value.into(),
                Switch(Some(Variable::File(path))) => read(path)
                    .and_then(from_file)
                    .with_context(|| format!("cannot set {origin}"))?,
                Switch(Some(Variable::Forward)) => {
                    match host.iter().find(|(other, _)| other == name) {
                        Some((_, value)) => value.clone(),
                        // Whoever would set it otherwise still does.
                        None => continue,
                    }
                }
            };
            exact.push(((*name).to_owned(), value));
        }

        host.retain(|(name, _)| {
            let name = name.to_string_lossy();
            !self.exact.contains_key(&*name) && !self.matches(&name, false)
        });
        let matching = host
            .iter()
            .filter_map(|(name, value)| Some((name.to_str()?, value)))
            .filter(|(name, _)| {
                self.matches(name, true)
                    && is_plain(name)
                    && !self.is_reserved(name)
                    && !matches_any(self.claims.decided, name)
            })
            .map(|(name, value)| (name.to_owned(), value.clone()))
            .collect();
        host.extend(
            exact
                .iter()
                .map(|(name, value)| (name.into(), value.clone())),
        );
        Ok(Found {
            exact,
            matching,
            off,
            environment: host,
        })
    }

    /// Whether a pattern passes this name on, or switches it off.
    fn matches(&self, name: &str, is_passed_on: bool) -> bool {
        self.patterns
            .iter()
            .any(|(pattern, passed_on)| *passed_on == is_passed_on && matches(pattern, name))
    }
}

impl Found {
    /// Adds the variables to rules from everywhere else.
    pub fn combine(self, rules: Vec<Rule>) -> Vec<Rule> {
        let variable = |(name, value)| Rule::Variable(name, value);
        // The last one with a name counts.
        let mut all: Vec<_> = self.matching.into_iter().map(variable).collect();
        all.extend(
            rules
                .into_iter()
                .filter(|rule| !matches!(rule, Rule::Variable(name, _) if self.off.contains(name))),
        );
        all.extend(self.exact.into_iter().map(variable));
        all
    }
}

/// A line break at the end does not count, because editors add it.
fn from_file(mut content: Vec<u8>) -> Result<OsString> {
    if content.last() == Some(&b'\n') {
        content.pop();
        if content.last() == Some(&b'\r') {
            content.pop();
        }
    }
    let value = OsString::from_vec(content);
    ensure!(is_possible(&value), "its file contains a zero");
    Ok(value)
}

fn is_possible(value: &OsStr) -> bool {
    !value.as_bytes().contains(&0)
}

/// Whether every shell accepts it as a name. ssh would take some other characters for a pattern.
fn is_plain(name: &str) -> bool {
    !name.starts_with(|c: char| c.is_ascii_digit())
        && !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn matches_any(patterns: &[&[&str]], name: &str) -> bool {
    patterns
        .iter()
        .copied()
        .flatten()
        .any(|pattern| matches(pattern, name))
}

/// A `*` stands for any number of characters.
fn matches(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(mut rest) = name.strip_prefix(parts.next().unwrap_or_default()) else {
        return false;
    };
    let Some(last) = parts.next_back() else {
        // There is no star.
        return rest.is_empty();
    };
    for part in parts {
        match rest.split_once(part) {
            Some((_, after)) => rest = after,
            None => return false,
        }
    }
    rest.ends_with(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_config::{Config, Layer, Source};

    const CLAIMS: Claims = Claims {
        reserved: &[&["TOOL_CONFIG*"]],
        decided: &[&["AGENT_*"]],
    };

    fn entries(content: &str) -> Entries<Variable> {
        let folder = std::env::temp_dir();
        let mut config = Config::default();
        let layer = Layer::parse(&format!("[env]\n{content}")).unwrap();
        config.apply(layer, &Source::File(folder.join("hotdesk.toml")));
        config.env
    }

    fn find(content: &str, host: &[(&str, &str)]) -> Result<Found> {
        let entries = entries(content);
        let host = host.iter().map(|(name, value)| (name.into(), value.into()));
        Wanted::new(&entries, CLAIMS)?.find(host, &|path| {
            assert_eq!(path, Path::new("/token"));
            Ok(b"secret\n".to_vec())
        })
    }

    /// The variables of a session for which hotdesk itself sets some.
    fn session(content: &str, host: &[(&str, &str)], own: &[(&str, &str)]) -> Vec<String> {
        let own = own
            .iter()
            .map(|(name, value)| Rule::Variable((*name).to_owned(), value.into()))
            .collect();
        let rules = find(content, host).unwrap().combine(own);
        let plan = hotdesk_rules::Plan::new(rules).unwrap();
        let mut variables: Vec<_> = plan
            .variables
            .iter()
            .map(|(name, value)| format!("{name}={}", value.display()))
            .collect();
        variables.sort();
        variables
    }

    #[test]
    fn there_are_three_kinds() {
        let content = "FIXED = \"1\"\nTOKEN = { file = \"/token\" }\nA = { forward = true }\n\
                       MISSING = { forward = true }\n\"RUST_*\" = { forward = true }";
        let host = [
            ("A", "a"),
            ("B", "b"),
            ("RUST_LOG", "debug"),
            ("FIXED", "0"),
            ("RUST_%", "unusual"),
        ];
        assert_eq!(
            session(content, &host, &[]),
            ["A=a", "FIXED=1", "RUST_LOG=debug", "TOKEN=secret"]
        );
    }

    #[test]
    fn an_exact_name_wins_over_patterns_and_hotdesk() {
        let host = [
            ("RUST_LOG", "host"),
            ("RUST_A", "host"),
            ("EDITOR", "host"),
            ("LANG", "host"),
        ];
        let own = [("EDITOR", "own"), ("LANG", "own"), ("PAGER", "own")];
        assert_eq!(
            session(
                "\"*\" = { forward = true }\nRUST_LOG = \"exact\"\nRUST_A = false\nEDITOR = \"exact\"\n\
                 PAGER = false",
                &host,
                &own
            ),
            // The pattern does not replace what hotdesk sets.
            ["EDITOR=exact", "LANG=own", "RUST_LOG=exact"]
        );
        // A variable that the host does not have changes nothing.
        assert_eq!(
            session("PAGER = { forward = true }", &[], &own[2..]),
            ["PAGER=own"]
        );
    }

    #[test]
    fn a_pattern_that_is_switched_off_wins_over_others() {
        let host = [("AWS_KEY", "1"), ("AWS_REGION", "2"), ("OTHER", "3")];
        assert_eq!(
            session(
                "\"*\" = { forward = true }\n\"AWS_*\" = false\nAWS_REGION = { forward = true }",
                &host,
                &[]
            ),
            ["AWS_REGION=2", "OTHER=3"]
        );
    }

    #[test]
    fn patterns_leave_out_what_others_decide_about() {
        let host = [
            ("PATH", "/bin"),
            ("TMPDIR", "/x"),
            ("SSH_AUTH_SOCK", "/x"),
            ("https_proxy", "x"),
            ("TOOL_CONFIG_1", "x"),
            ("AGENT_SESSION", "x"),
            ("A", "a"),
        ];
        assert_eq!(session("\"*\" = { forward = true }", &host, &[]), ["A=a"]);
        // By its name, everything of the agent can be passed on.
        let content = "AGENT_SESSION = { forward = true }";
        assert_eq!(session(content, &host, &[]), ["AGENT_SESSION=x"]);
    }

    #[test]
    fn others_see_the_environment_as_the_user_wants_it() {
        let found = find(
            "AGENT_KEY = { file = \"/token\" }\nAGENT_A = false\n\"AGENT_B*\" = false",
            &[
                ("AGENT_KEY", "host"),
                ("AGENT_A", "1"),
                ("AGENT_B1", "1"),
                ("AGENT_C", "1"),
            ],
        )
        .unwrap();
        let expected: [(OsString, OsString); 2] = [
            ("AGENT_C".into(), "1".into()),
            ("AGENT_KEY".into(), "secret".into()),
        ];
        assert_eq!(found.environment, expected);
    }

    #[test]
    fn unsuitable_names_are_refused() {
        for (content, reason) in [
            ("PATH = \"/bin\"", "the session depends on it"),
            ("HTTPS_PROXY = false", "the session depends on it"),
            ("SSH_AUTH_SOCK = { forward = true }", "the session depends"),
            ("DYLD_INSERT_LIBRARIES = \"x\"", "the session depends on it"),
            ("TOOL_CONFIG_COUNT = \"1\"", "the session depends on it"),
            ("\"A*\" = \"1\"", "can only be passed on"),
            ("\"A*\" = { file = \"/token\" }", "can only be passed on"),
            ("\"A B\" = \"1\"", "unusual name"),
            ("\"A=B\" = \"1\"", "unusual name"),
            ("\"A?*\" = { forward = true }", "unusual name"),
            ("1A = \"1\"", "unusual name"),
            ("\"\" = \"1\"", "unusual name"),
        ] {
            let error = find(content, &[]).err().unwrap().to_string();
            assert!(error.contains(reason), "{content}: {error}");
            assert!(error.contains("hotdesk.toml"), "{error}");
        }
    }

    #[test]
    fn only_the_last_line_break_of_a_file_is_removed() {
        for (content, value) in [
            ("a", "a"),
            ("a\n", "a"),
            ("a\r\n", "a"),
            ("a\nb\n\n", "a\nb\n"),
            (" a ", " a "),
            ("", ""),
        ] {
            assert_eq!(from_file(content.into()).unwrap(), value);
        }
        let error = from_file(b"sec\0ret".to_vec()).unwrap_err().to_string();
        assert!(!error.contains("sec"), "{error}");
    }

    #[test]
    fn stars_match_anything() {
        for (pattern, name) in [
            ("*", "A"),
            ("A*", "A"),
            ("A*", "AB"),
            ("*B", "AB"),
            ("A*C", "ABC"),
            ("A*B*C", "A_B_B_C"),
            ("A", "A"),
        ] {
            assert!(matches(pattern, name), "{pattern} {name}");
        }
        for (pattern, name) in [
            ("A", "AB"),
            ("A*", "BA"),
            ("*A", "AB"),
            ("A*A", "A"),
            ("A*B*C", "ACB"),
            ("A*", "a"),
        ] {
            assert!(!matches(pattern, name), "{pattern} {name}");
        }
    }
}
