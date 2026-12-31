//! How a session uses a prepared shell: every login shell enters it.

use std::ffi::OsString;

use hotdesk_rules::{File, Rule};

const ENTER: &str = include_str!("enter.sh");

/// Every login shell reads this.
const PROFILE: &str = "/etc/profile.d/hotdesk-dev-shell.sh";

/// Tells the script which variables a shell can change.
const VARIABLES: &str = "/etc/hotdesk/variables";

/// Variables that a shell can always change, unless the user has set them.
const OPEN: &[&str] = &["XDG_DATA_DIRS", "LANG", "EDITOR"];

/// What a session needs to use the shell on its disk with the name [`hotdesk_shell_disk::SERIAL`]. `deletion` is the
/// command that deletes the shell.
pub fn session_rules(deletion: &str) -> [Rule; 2] {
    [
        hotdesk_shell_disk::show(deletion),
        Rule::File(File::new(PROFILE, ENTER)),
    ]
}

/// The command that runs another one in the dev shell. Every login shell enters it.
pub fn inside(command: Vec<OsString>) -> Vec<OsString> {
    let shell = ["bash", "--login", "-c", "exec \"$@\"", "bash"].map(OsString::from);
    shell.into_iter().chain(command).collect()
}

/// Decides between a dev shell and the variables of the user in a session: those that the user has set by their
/// names stay as they are, and those that are off stay away, but the shell can replace what was only `matching`
/// a pattern. All of them are plain names.
pub fn priorities(exact: &[String], off: &[String], matching: &[String]) -> Option<Rule> {
    if exact.is_empty() && off.is_empty() && matching.is_empty() {
        return None;
    }
    let open: Vec<_> = OPEN
        .iter()
        .copied()
        .filter(|name| !exact.iter().any(|other| other == name))
        .chain(matching.iter().map(String::as_str))
        .collect();
    let content = format!(
        "hotdesk_open=\"{}\"\nhotdesk_off=\"{}\"\n",
        open.join(" "),
        off.join(" ")
    );
    Some(Rule::File(File::new(VARIABLES, content)))
}

/// Runs the script for login shells on this computer, with `bash`. It only sets variables and reads two files, which are
/// temporary here, and it uses no programs.
#[cfg(test)]
mod integration {
    use super::*;
    use std::{fs, path::Path, process::Command};

    /// Enters a stand-in for a shell with these variables, and returns some of them.
    fn enter(priorities: Option<Rule>, variables: &[(&str, &str)]) -> String {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name).display().to_string();
        if let Some(rule) = priorities {
            let Rule::File(file) = rule else {
                panic!("{rule:?}");
            };
            assert_eq!(file.target, Path::new(VARIABLES));
            fs::write(path("variables"), file.content).unwrap();
        }
        let shell = "for name in EDITOR LANG RUST_LOG RUST_SRC SET OFF OFF2 OTHER; do\n\
                     export $name=shell; done; IFS=:; export PATH=\"/shell:$PATH\"";
        fs::write(path("shell"), shell).unwrap();
        let script = ENTER
            .replace(VARIABLES, &path("variables"))
            .replace("/opt/hotdesk/dev-shell/environment", &path("shell"));
        // Notices if the script gets another path, which this test would have to replace as well.
        let lines = script.lines().filter(|line| !line.trim().starts_with('#'));
        for word in lines.flat_map(|line| line.split([' ', '"', '\'', '=', ';', '<', '>'])) {
            let is_ours = word == "/dev/null" || Path::new(word).starts_with(folder.path());
            assert!(is_ours || !word.starts_with('/'), "{word}");
        }
        fs::write(path("enter"), script).unwrap();
        let show = "set -eu; . \"$1\"; [[ $PATH == /shell:* ]]; [[ -z ${!hotdesk_*} ]]\n\
                    for name in EDITOR LANG RUST_LOG RUST_SRC SET OFF OTHER; do\n\
                    echo \"$name=${!name-}\"; done; [ -z \"${OFF2-}\" ] || echo OFF2";
        let output = Command::new("bash")
            .args(["--norc", "-c"])
            .arg(format!("PATH=/missing; {show}"))
            .args(["bash", &path("enter")])
            .current_dir(&folder)
            .env_clear()
            .env("HOME", folder.path())
            .env("PATH", std::env::var_os("PATH").unwrap())
            // Otherwise, Bash asks macOS for the language when LANG is unset, and crashes now and then.
            .env("LC_ALL", "C")
            .envs(variables.iter().copied())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().replace('\n', " ")
    }

    #[test]
    fn the_user_wins_over_the_shell_and_the_shell_over_patterns() {
        let set = |names: &[&'static str]| -> Vec<_> {
            names.iter().map(|name| (*name, "set")).collect()
        };
        let names =
            |names: &[&str]| -> Vec<_> { names.iter().map(|name| (*name).to_owned()).collect() };
        assert_eq!(priorities(&[], &[], &[]), None);
        assert_eq!(
            enter(None, &set(&["EDITOR", "LANG", "SET"])),
            "EDITOR=shell LANG=shell RUST_LOG=shell RUST_SRC=shell SET=set OFF=shell OTHER=shell OFF2 "
        );
        let rule = priorities(
            &names(&["EDITOR", "SET"]),
            &names(&["OFF", "OFF2"]),
            &names(&["RUST_SRC"]),
        );
        assert_eq!(
            enter(rule, &set(&["EDITOR", "LANG", "RUST_SRC", "SET"])),
            "EDITOR=set LANG=shell RUST_LOG=shell RUST_SRC=shell SET=set OFF= OTHER=shell "
        );
        // Also if everything is up to the user
        let rule = priorities(&names(&["EDITOR", "LANG", "XDG_DATA_DIRS"]), &[], &[]);
        assert_eq!(
            enter(rule, &set(&["EDITOR", "LANG"])),
            "EDITOR=set LANG=set RUST_LOG=shell RUST_SRC=shell SET=shell OFF=shell OTHER=shell OFF2 "
        );
    }
}
