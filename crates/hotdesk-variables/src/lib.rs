//! Which environment variables a session gets because the user wants it.
//!
//! An entry with an exact name wins over everything: over the dev shell, over patterns, and over what other
//! parts of hotdesk set or pass on. A pattern only adds what nobody else decides about.

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
};

use anyhow::{Context, Result, bail, ensure};
use hotdesk_config::{Entries, Section, Setting, Switch, Variable};
use hotdesk_rules::Rule;
use hotdesk_ssh::{is_plain, max_value};

/// Cannot be changed, because the session depends on them. This also has those that mean something to ssh, to the shell or to
/// what every program loads. On the host, nothing gets them under their names, but in the VM, they reach the SSH server and
/// everything after it.
const RESERVED: &[&str] = &[
    // The user and the shell in the VM
    "HOME",
    "LOGNAME",
    "OLDPWD",
    "PATH",
    "PWD",
    "SHELL",
    "SHLVL",
    // ssh passes it on by itself.
    "TERM",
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
    // On Linux, the C library loads code from there if a locale has a character set of its own.
    "GCONV_PATH",
    "LD_*",
    "OPENSSL_CONF",
    "OPENSSL_ENGINES",
    "OPENSSL_MODULES",
    "SHELLOPTS",
    "SSH_*",
    "HOTDESK_*",
];

/// The length that a value can have. Longer than any secret
fn max_size(name: &str) -> u64 {
    max_value(name) as u64
}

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
    /// Variables that match are passed on.
    patterns: Vec<&'a str>,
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

/// All variables of a session, and who has decided about them.
pub struct Combined {
    pub rules: Vec<Rule>,
    /// The user has set these by their names,
    pub exact: Vec<String>,
    /// has switched these off,
    pub off: Vec<String>,
    /// and only passes these on with a pattern.
    pub matching: Vec<String>,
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
            Section::Env.explain(name, wanted.add(name, setting))?;
        }
        Ok(wanted)
    }

    fn add(&mut self, name: &'a str, setting: &'a Setting<Switch<Variable>>) -> Result<()> {
        let origin = format!(
            "the variable '{name}' in the configuration in {}",
            setting.source
        );
        if name.contains('*') {
            let start = name.strip_suffix('*').unwrap_or_default();
            ensure!(
                name == "*" || is_plain(start),
                "{origin} has an unusual name. A '*' can only be at the end"
            );
            match &setting.value {
                // This was only about the entry in a more general file.
                Switch(None) => {}
                Switch(Some(Variable::Forward)) => self.patterns.push(name),
                Switch(Some(_)) => {
                    bail!("{origin} has no single name, so it can only be passed on")
                }
            }
        } else {
            ensure!(is_plain(name), "{origin} has an unusual name");
            ensure!(
                !self.is_reserved(name),
                "{origin} cannot be changed, because the session depends on it"
            );
            self.exact.insert(name, (&setting.value, origin));
        }
        Ok(())
    }

    fn is_reserved(&self, name: &str) -> bool {
        matches_any(&[RESERVED], name) || matches_any(self.claims.reserved, name)
    }

    /// Calls `check` with each file that has a value, and with the length that is possible.
    pub fn check_files(&self, check: &dyn Fn(&Path, u64) -> Result<()>) -> Result<()> {
        for (name, (value, origin)) in &self.exact {
            if let Switch(Some(Variable::File(path))) = value {
                let result = check(path, max_size(name));
                let result = result.with_context(|| format!("cannot set {origin}"));
                Section::Env.explain(name, result)?;
            }
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.exact.is_empty() && self.patterns.is_empty()
    }

    /// Reads all values. `host` is the environment of the host, and `read` gets a file and its possible length.
    pub fn find(
        &self,
        host: impl Iterator<Item = (OsString, OsString)>,
        read: &dyn Fn(&Path, u64) -> Result<Vec<u8>>,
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
                Switch(Some(Variable::File(path))) => {
                    let value = read(path, max_size(name)).and_then(from_file);
                    let value = value.with_context(|| format!("cannot set {origin}"));
                    Section::Env.explain(name, value)?
                }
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

        host.retain(|(name, _)| !self.exact.contains_key(&*name.to_string_lossy()));
        let matching = host
            .iter()
            .filter_map(|(name, value)| Some((name.to_str()?, value)))
            .filter(|(name, _)| {
                self.patterns.iter().any(|pattern| matches(pattern, name))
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
}

impl Found {
    /// Those that the user has set by their names or passes on with a pattern
    pub fn names(&self) -> Vec<String> {
        let all = self.exact.iter().chain(&self.matching);
        all.map(|(name, _)| name.clone()).collect()
    }

    /// Only those that the user has set by their names, with their values
    pub fn exact(&self) -> impl Iterator<Item = (OsString, OsString)> {
        self.exact
            .iter()
            .map(|(name, value)| (name.into(), value.clone()))
    }

    /// Adds the variables to rules from everywhere else.
    pub fn combine(mut self, mut rules: Vec<Rule>) -> Combined {
        let names = |variables: &[(String, _)]| -> Vec<_> {
            variables.iter().map(|(name, _)| name.clone()).collect()
        };
        let set: Vec<_> = rules
            .iter()
            .filter_map(|rule| match rule {
                Rule::Variable(name, _) => Some(name.clone()),
                _ => None,
            })
            .collect();
        self.matching.retain(|(name, _)| !set.contains(name));
        let (exact, matching) = (names(&self.exact), names(&self.matching));
        rules.retain(|rule| !matches!(rule, Rule::Variable(name, _) if self.off.contains(name)));
        // The last one with a name counts.
        let own = self.matching.into_iter().chain(self.exact);
        rules.extend(own.map(|(name, value)| Rule::Variable(name, value)));
        Combined {
            rules,
            exact,
            off: self.off,
            matching,
        }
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

/// Those of the host's variables that an agent gets without being asked for. `fits` decides about the name and the value,
/// and does not have to know what never makes sense in a VM.
pub fn forwarded(
    variables: impl Iterator<Item = (OsString, OsString)>,
    fits: impl Fn(&str, &OsStr) -> bool,
) -> impl Iterator<Item = (String, OsString)> {
    variables.filter_map(move |(name, value)| {
        let name = name.into_string().ok()?;
        (is_plain(&name) && !is_host_path(&value) && fits(&name, &value)).then_some((name, value))
    })
}

/// Whether the value of a variable is a path of the host. It leads to a program, socket, certificate or folder that only
/// exists there.
pub fn is_host_path(value: &OsStr) -> bool {
    matches!(value.as_bytes().first(), Some(b'/' | b'~'))
}

/// Whether one of these names and patterns stands for the variable.
pub fn matches_any(patterns: &[&[&str]], name: &str) -> bool {
    patterns
        .iter()
        .copied()
        .flatten()
        .any(|pattern| matches(pattern, name))
}

/// Whether there can be a variable that one of these patterns and the other one stand for.
pub fn overlaps_any(patterns: &[&str], other: &str) -> bool {
    let start = other.trim_end_matches('*');
    // One of them is at least as general as the other.
    patterns
        .iter()
        .any(|pattern| matches(pattern, start) || matches(other, pattern.trim_end_matches('*')))
}

/// A `*` at the end stands for any number of characters.
fn matches(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(start) => name.starts_with(start),
        None => name == pattern,
    }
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
        Wanted::new(&entries, CLAIMS)?.find(host, &|path, max| {
            assert_eq!(path, Path::new("/token"));
            assert!(max > 100_000);
            Ok(b"secret\n".to_vec())
        })
    }

    /// The variables of a session for which hotdesk itself sets some.
    fn session(content: &str, host: &[(&str, &str)], own: &[(&str, &str)]) -> Vec<String> {
        let own = own
            .iter()
            .map(|(name, value)| Rule::Variable((*name).to_owned(), value.into()))
            .collect();
        let rules = find(content, host).unwrap().combine(own).rules;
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
    fn only_plain_names_without_paths_are_passed_on() {
        let names = |variables: &[(&str, &str)]| -> Vec<_> {
            let variables = variables.iter();
            let variables = variables.map(|(name, value)| (name.into(), value.into()));
            let found = forwarded(variables, |name, value| name != "NO" && value != "no");
            found.map(|(name, _)| name).collect()
        };
        let kept = [("A_1", "x"), ("a", ""), ("B", "a/b"), ("C", "https://a")];
        assert_eq!(names(&kept), ["A_1", "a", "B", "C"]);
        let dropped = [
            ("NO", "x"),
            ("A", "no"),
            ("A", "/etc/x"),
            ("A", "~/x"),
            ("A*", "x"),
            ("A B", "x"),
            ("A,B", "x"),
            ("A\nB", "x"),
            ("-A", "x"),
            ("Ä", "x"),
            ("1A", "x"),
            ("", "x"),
        ];
        assert_eq!(names(&dropped), [""; 0]);
        let broken = OsString::from_vec(b"A\xff".to_vec());
        let mut found = forwarded([(broken, "x".into())].into_iter(), |_, _| true);
        assert_eq!(found.next(), None);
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
    fn a_pattern_that_is_switched_off_is_as_good_as_missing() {
        let host = [("AWS_KEY", "1"), ("AWS_REGION", "2"), ("OTHER", "3")];
        assert_eq!(
            session(
                "\"*\" = false\n\"AWS_*\" = { forward = true }\n\"AWS_R*\" = false",
                &host,
                &[("OTHER", "own")]
            ),
            ["AWS_KEY=1", "AWS_REGION=2", "OTHER=own"]
        );
    }

    #[test]
    fn patterns_can_be_about_the_same_variables() {
        let patterns = &["AGENT_*", "ONE"];
        for other in ["AGENT_*", "AGENT_A*", "AGENT_A", "A*", "*", "O*", "ONE"] {
            assert!(overlaps_any(patterns, other), "{other}");
        }
        for other in ["AGENT", "B*", "ONE_*", "ON"] {
            assert!(!overlaps_any(patterns, other), "{other}");
        }
    }

    #[test]
    fn it_is_known_who_has_decided() {
        let host = [("RUST_LOG", "1"), ("RUST_A", "2"), ("RUST_OWN", "3")];
        let content = "\"RUST_*\" = { forward = true }\nRUST_A = \"1\"\nB = false\n\
                       MISSING = { forward = true }";
        let own = vec![Rule::Variable("RUST_OWN".to_owned(), "own".into())];
        let combined = find(content, &host).unwrap().combine(own);
        assert_eq!(combined.exact, ["RUST_A"]);
        assert_eq!(combined.off, ["B"]);
        assert_eq!(combined.matching, ["RUST_LOG"]);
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
            "AGENT_KEY = { file = \"/token\" }\nAGENT_A = false",
            &[("AGENT_KEY", "host"), ("AGENT_A", "1"), ("AGENT_C", "1")],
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
            ("GCONV_PATH = \"/project\"", "the session depends on it"),
            ("TOOL_CONFIG_COUNT = \"1\"", "the session depends on it"),
            ("\"A*\" = \"1\"", "can only be passed on"),
            ("\"A*\" = { file = \"/token\" }", "can only be passed on"),
            ("\"A B\" = \"1\"", "unusual name"),
            ("\"A=B\" = \"1\"", "unusual name"),
            ("\"A?*\" = { forward = true }", "unusual name"),
            ("\"*A\" = { forward = true }", "only be at the end"),
            ("\"A*B\" = false", "only be at the end"),
            ("\"A**\" = { forward = true }", "only be at the end"),
            ("TERM = false", "the session depends on it"),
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
    fn a_star_matches_any_end() {
        for (pattern, name) in [("*", "A"), ("A*", "A"), ("A*", "AB"), ("A", "A")] {
            assert!(matches(pattern, name), "{pattern} {name}");
        }
        for (pattern, name) in [("A", "AB"), ("A*", "BA"), ("A*", "a")] {
            assert!(!matches(pattern, name), "{pattern} {name}");
        }
    }
}
