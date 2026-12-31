//! Lets Antigravity's own sandbox for commands show what the VM shows.
//!
//! The sandbox only shows the folder in which Antigravity starts, and what its rules for files allow. So hotdesk passes
//! a rule for everything that the VM has from the host, as a setting for one session, which Antigravity never saves.
//! Such rules also allow Antigravity to change files without a question, so there are none if the sandbox is certain to
//! be off.

use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
};

use hotdesk_rules::{Access, Plan};
use serde_json::{Map, Value};

use crate::{
    Section,
    preferences::{ALLOW, MODE, PERMISSIONS, SANDBOX},
    settings::{Provider, provider_in},
};

/// The mode of Antigravity that always uses the sandbox. It is also the usual one with a Google account.
const AUTO: &str = "auto";

/// Linux limits the length of a command, and an agent can write any number of rules into the settings.
const MAX_LENGTH: usize = 64 << 10;

/// What the sandbox should show, by the paths in the VM
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Shown {
    pub writable: BTreeSet<PathBuf>,
    pub readable: BTreeSet<PathBuf>,
}

impl Shown {
    /// The folders of the host and the caches in this plan. `current` is where Antigravity starts.
    pub fn new(plan: &Plan, current: &Path) -> Self {
        let mut shown = Self::default();
        // Antigravity protects this one, even if a rule allows the folder around it.
        shown.writable.insert(current.to_owned());
        for mount in &plan.mounts {
            // Everything that the user knows has the same path on both sides. The others are for hotdesk and
            // Antigravity themselves, such as the state with the settings, which the sandbox protects.
            if mount.source != mount.target {
                continue;
            }
            if mount.access != Access::Writable {
                shown.readable.insert(mount.target.clone());
                continue;
            }
            // The same as above
            let git = mount.target.join(".git");
            if git.is_dir() && !git.is_symlink() {
                shown.writable.insert(git);
            }
            shown.writable.insert(mount.target.clone());
        }
        let caches = plan.caches.iter().map(|cache| cache.target.clone());
        shown.writable.extend(caches);
        shown
    }

    /// The rules, and the paths for which there cannot be one
    fn rules(&self) -> (Vec<String>, Vec<&Path>) {
        // If the user denies writing to a folder, the sandbox only shows it because of the rule for reading.
        let writable = self.writable.iter();
        let writable = writable.map(|path| (["read_file", "write_file"].as_slice(), path));
        let readable = self.readable.iter();
        let readable = readable.map(|path| (["read_file"].as_slice(), path));
        let (mut rules, mut left_out) = (Vec::new(), Vec::new());
        for (tools, path) in writable.chain(readable) {
            match path.to_str() {
                // It stands for any text, and nothing makes it stand for itself.
                Some(text) if !text.contains('*') => {
                    rules.extend(tools.iter().map(|tool| format!("{tool}({text})")));
                }
                _ => left_out.push(path.as_path()),
            }
        }
        (rules, left_out)
    }
}

/// Where a command line has the settings for this session
enum Given {
    Nothing,
    /// The position of the argument, what is before the settings in it, and the settings
    Object(usize, &'static str, Map<String, Value>),
    /// Something else, usually the name of a file
    Other,
}

impl Section {
    /// Adds what opens the sandbox to the arguments of Antigravity, and returns what the user should know.
    pub fn open_sandbox(
        &self,
        arguments: &[OsString],
        shown: &Shown,
    ) -> (Vec<OsString>, Vec<String>) {
        let unchanged = |warnings| (arguments.to_vec(), warnings);
        let without = |reason: &str| {
            unchanged(vec![format!(
                "{reason}, so Antigravity's own sandbox can hide folders from its commands that the VM has"
            )])
        };
        let (position, start, mut own) = match given(arguments) {
            Given::Nothing => (None, "", Map::new()),
            Given::Object(position, start, own) => (Some(position), start, own),
            Given::Other => return without("hotdesk can only add to --settings if it is JSON"),
        };
        let Some(of_file) = &self.settings else {
            return without("hotdesk cannot read Antigravity's settings");
        };
        let mut settings = of_file.clone();
        settings.extend(own.clone());
        if !can_be_on(arguments, &settings) {
            return unchanged(Vec::new());
        }
        let permissions = own
            .entry(PERMISSIONS)
            .or_insert_with(|| Map::new().into())
            .as_object_mut();
        // Antigravity says what is wrong with it.
        let Some(permissions) = permissions else {
            return unchanged(Vec::new());
        };
        // This list replaces the one in the user's settings. Antigravity would not start with anything but text in it.
        let of_file = || {
            let list = of_file.get(PERMISSIONS)?.get(ALLOW)?;
            let rules = list.as_array()?.iter().filter(|rule| rule.is_string());
            Some(rules.cloned().collect())
        };
        let allow = permissions
            .entry(ALLOW)
            .or_insert_with(|| Value::Array(of_file().unwrap_or_default()));
        let Some(allow) = allow.as_array_mut() else {
            return unchanged(Vec::new());
        };
        let (rules, left_out) = shown.rules();
        allow.extend(rules.into_iter().map(Value::from));

        let settings = Value::from(own).to_string();
        if settings.len() > MAX_LENGTH {
            return without("there are too many rules in Antigravity's settings");
        }
        let mut arguments = arguments.to_vec();
        let (replaced, new) = match position {
            Some(position) => (position..position + 1, vec![format!("{start}{settings}")]),
            None => (0..0, vec!["--settings".to_owned(), settings]),
        };
        arguments.splice(replaced, new.into_iter().map(OsString::from));
        let warnings = left_out.iter().map(|path| {
            format!(
                "Antigravity's own sandbox can hide {} from its commands, because Antigravity has no rule for a path \
                 with such a character",
                path.display()
            )
        });
        (arguments, warnings.collect())
    }
}

/// Whether commands can run in the sandbox with these settings, which include those of the command line.
fn can_be_on(arguments: &[OsString], settings: &Map<String, Value>) -> bool {
    let has_option = options(arguments).any(|(_, name, value)| {
        name == "sandbox" && value.is_none_or(|value| value != "false" && value != "0")
    });
    if has_option || settings.get(SANDBOX) == Some(&Value::Bool(true)) {
        return true;
    }
    // Antigravity does not offer the mode with a key.
    if provider_in(settings) == Provider::Key {
        return false;
    }
    let chosen = options(arguments).filter(|(_, name, _)| *name == "mode");
    let chosen = chosen.last().and_then(|(position, _, value)| {
        value.or_else(|| arguments.get(position + 1).map(OsString::as_os_str))
    });
    match (chosen, settings.get(MODE)) {
        (Some(mode), _) => mode == AUTO,
        (None, Some(Value::String(mode))) => mode == AUTO,
        (None, _) => true,
    }
}

/// The last one is the only one that counts.
fn given(arguments: &[OsString]) -> Given {
    let last = options(arguments).filter(|(_, name, _)| *name == "settings");
    let Some((position, _, value)) = last.last() else {
        return Given::Nothing;
    };
    let (position, start, text) = match value {
        Some(value) => (position, "--settings=", value),
        None => match arguments.get(position + 1) {
            Some(value) => (position + 1, "", value.as_os_str()),
            // Antigravity says that something is missing.
            None => return Given::Other,
        },
    };
    match serde_json::from_slice(text.as_encoded_bytes()) {
        Ok(settings) => Given::Object(position, start, settings),
        Err(_) => Given::Other,
    }
}

/// Everything that looks like an option, with its position and what comes after a `=`. Antigravity accepts one dash or
/// two.
fn options(arguments: &[OsString]) -> impl Iterator<Item = (usize, &str, Option<&OsStr>)> {
    let options = arguments.iter().take_while(|argument| *argument != "--");
    options.enumerate().filter_map(|(position, argument)| {
        let text = argument.to_str()?;
        let text = text.strip_prefix("--").or_else(|| text.strip_prefix('-'))?;
        Some(match text.split_once('=') {
            Some((name, value)) => (position, name, Some(OsStr::new(value))),
            None => (position, text, None),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_rules::{Cache, Mount, Rule};
    use serde_json::json;
    use std::fs;

    const READ: &str = "read_file(/project)";
    const RULE: &str = "write_file(/project)";

    fn section(settings: &Value) -> Section {
        Section {
            settings: settings.as_object().cloned(),
            ..Section::default()
        }
    }

    fn shown() -> Shown {
        Shown {
            writable: ["/project".into()].into(),
            ..Shown::default()
        }
    }

    fn open(settings: &Value, arguments: &[&str]) -> (Vec<String>, Vec<String>) {
        let arguments: Vec<_> = arguments.iter().map(OsString::from).collect();
        let (arguments, warnings) = section(settings).open_sandbox(&arguments, &shown());
        let arguments = arguments.into_iter();
        let arguments = arguments.map(|argument| argument.into_string().unwrap());
        (arguments.collect(), warnings)
    }

    /// The settings in the first arguments, which are the usual place
    fn added(settings: &Value, arguments: &[&str]) -> Value {
        let (found, warnings) = open(settings, arguments);
        assert_eq!(warnings, [""; 0]);
        assert_eq!(found[0], "--settings");
        assert_eq!(found[2..], *arguments);
        serde_json::from_str(&found[1]).unwrap()
    }

    #[test]
    fn everything_that_the_user_shares_is_shown() {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        let (project, linked) = (root.join("project"), root.join("linked"));
        fs::create_dir_all(project.join(".git")).unwrap();
        fs::create_dir(&linked).unwrap();
        fs::write(linked.join(".git"), "gitdir: elsewhere").unwrap();
        let mount = |path: &Path, access| Rule::Mount(Mount::same_path(path, access));
        let others = Access::Optional { together: true };
        let plan = Plan::new(vec![
            mount(&project, Access::Writable),
            mount(&linked, Access::Writable),
            mount(Path::new("/read-only"), Access::ReadOnly),
            mount(Path::new("/git"), Access::Readable),
            mount(Path::new("/other"), others),
            Rule::Mount(Mount {
                source: "/state".into(),
                target: "/home/agent/.hotdesk/.gemini".into(),
                access: Access::Writable,
            }),
            Rule::Cache(Cache {
                name: "a".to_owned(),
                key: ":repo".to_owned(),
                target: "/home/agent/.cache/a".into(),
                within: "/home/agent".into(),
                extension: None,
                file: None,
            }),
        ])
        .unwrap();
        let expected = Shown {
            writable: [
                project.clone(),
                project.join(".git"),
                project.join("sub"),
                linked,
                "/home/agent/.cache/a".into(),
            ]
            .into(),
            readable: ["/read-only", "/git", "/other"].map(PathBuf::from).into(),
        };
        assert_eq!(Shown::new(&plan, &project.join("sub")), expected);
    }

    #[test]
    fn a_rule_never_covers_more_than_its_path() {
        let shown = Shown {
            writable: ["/a [b] (c)?{d}", "/a*"].map(PathBuf::from).into(),
            readable: ["/nix".into()].into(),
        };
        let (rules, left_out) = shown.rules();
        let path = "/a [b] (c)?{d}";
        let [read, write] = ["read", "write"].map(|name| format!("{name}_file({path})"));
        assert_eq!(rules, [read, write, "read_file(/nix)".to_owned()]);
        assert_eq!(left_out, [Path::new("/a*")]);
        let section = section(&json!({}));
        let (arguments, warnings) = section.open_sandbox(&[], &shown);
        assert_eq!(arguments.len(), 2);
        assert!(!arguments[1].to_str().unwrap().contains('*'));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("/a*"), "{warnings:?}");
    }

    #[test]
    fn rules_are_only_there_if_the_sandbox_can_be_on() {
        let key = |mut settings: Value| {
            settings["modelProvider"] = "gemini".into();
            settings
        };
        let on = json!({ "enableTerminalSandbox": true });
        let edits = json!({ "agentMode": "accept-edits" });
        let auto = json!({ "agentMode": "auto" });
        let none: &[&str] = &[];
        for (settings, arguments, expected) in [
            (json!({}), none, true),
            (json!({}), &["--mode", "plan"], false),
            (json!({}), &["--mode=accept-edits"], false),
            (json!({}), &["--mode", "plan", "--sandbox"], true),
            (
                json!({}),
                &["--settings", r#"{"modelProvider":"gemini"}"#],
                false,
            ),
            (auto.clone(), none, true),
            (json!({ "agentMode": "" }), none, false),
            (edits.clone(), none, false),
            (edits.clone(), &["--mode", "auto"], true),
            (edits.clone(), &["-sandbox"], true),
            (edits.clone(), &["--sandbox=false"], false),
            (edits.clone(), &["--", "--sandbox"], false),
            (
                edits,
                &["--settings", r#"{"enableTerminalSandbox":true}"#],
                true,
            ),
            (on.clone(), &["--mode", "plan"], true),
            (
                on.clone(),
                &[
                    "--mode=plan",
                    r#"--settings={"enableTerminalSandbox":false}"#,
                ],
                false,
            ),
            (key(json!({})), none, false),
            (key(auto), none, false),
            (key(on), none, true),
            (key(json!({})), &["--sandbox"], true),
        ] {
            let (found, warnings) = open(&settings, arguments);
            assert_eq!(warnings, [""; 0]);
            let has_rule = found.iter().any(|argument| argument.contains(RULE));
            assert_eq!(has_rule, expected, "{settings} {arguments:?}");
            if !expected {
                assert_eq!(found, arguments);
            }
        }
    }

    #[test]
    fn rules_of_the_user_stay() {
        let settings = json!({
            "colorScheme": "dark",
            "permissions": { "allow": ["command(ls)", 1], "ask": ["b"], "deny": ["c"] },
        });
        // Antigravity itself adds the other lists.
        let expected = json!({ "permissions": { "allow": ["command(ls)", READ, RULE] } });
        assert_eq!(added(&settings, &["-p", "a b"]), expected);
        for wrong in [json!({ "allow": "a" }), json!([])] {
            let settings = json!({ "permissions": wrong });
            let expected = json!({ "permissions": { "allow": [READ, RULE] } });
            assert_eq!(added(&settings, &[]), expected);
        }
    }

    #[test]
    fn settings_on_the_command_line_win() {
        let settings = json!({ "permissions": { "allow": ["command(ls)"] } });
        let own = r#"{"model":"a","permissions":{"allow":["b"],"deny":["c"]}}"#;
        let joined =
            json!({ "model": "a", "permissions": { "allow": ["b", READ, RULE], "deny": ["c"] } });
        let parse = |text: &str| serde_json::from_str::<Value>(text).unwrap();
        // The first one does not count for Antigravity either.
        let (found, _) = open(&settings, &["--settings", "{}", "--settings", own, "-c"]);
        assert_eq!(found[..3], ["--settings", "{}", "--settings"]);
        assert_eq!(parse(&found[3]), joined);
        assert_eq!(found[4..], ["-c"]);
        let (found, _) = open(&settings, &["-c", &format!("-settings={own}")]);
        assert_eq!(found[0], "-c");
        assert_eq!(parse(found[1].strip_prefix("--settings=").unwrap()), joined);
        // Without a list of its own, that of the file still counts.
        let (found, _) = open(&settings, &["--settings", r#"{"model":"a"}"#]);
        let expected =
            json!({ "model": "a", "permissions": { "allow": ["command(ls)", READ, RULE] } });
        assert_eq!(parse(&found[1]), expected);
    }

    #[test]
    fn what_cannot_be_joined_stays_as_it_is() {
        let long = json!({ "permissions": { "allow": ["a".repeat(MAX_LENGTH)] } });
        for (settings, arguments, reason) in [
            (json!({}), &["--settings", "/a.json"] as &[&str], "JSON"),
            (json!({}), &["--settings"], "JSON"),
            // The file could turn the sandbox on.
            (
                json!({ "agentMode": "plan" }),
                &["--settings", "/a.json"],
                "JSON",
            ),
            (Value::Null, &[], "cannot read"),
            (long, &[], "too many rules"),
        ] {
            let (found, warnings) = open(&settings, arguments);
            assert_eq!(found, arguments);
            let [warning] = warnings.as_slice() else {
                panic!("{warnings:?}");
            };
            assert!(warning.contains(reason), "{warning}");
        }
        // Antigravity explains these.
        for wrong in [r#"{"permissions":1}"#, r#"{"permissions":{"allow":1}}"#] {
            let (found, warnings) = open(&json!({}), &["--settings", wrong]);
            assert_eq!((found[1].as_str(), warnings.len()), (wrong, 0));
        }
    }
}
