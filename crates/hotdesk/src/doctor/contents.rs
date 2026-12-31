//! Checks only what a single file says, for any computer.

use std::{collections::BTreeMap, iter, path::Path};

use anyhow::{Context, Result};
use hotdesk_config::Config;
use hotdesk_projects::Groups;
use hotdesk_rules::{Plan, Rule};
use hotdesk_session::check_memory;
use hotdesk_variables::Wanted;
use hotdesk_vm::check_devices;

use super::{
    Report, Status,
    attempt::{RESOURCES, check_entries},
};
use crate::{
    agent, caches,
    cli::Cli,
    configuration::{ANY_HOME, Configuration, GROUPS, read_any_global},
    extensions::nix,
    files,
    known_agents::{CLAIMS, facts, places},
};

/// Checks only what is in this file, as a global one. Neither this computer nor the environment has an influence, so
/// that it can also be checked for another computer. Returns whether there is no problem.
pub fn contents(cli: &Cli, file: &Path) -> Result<bool> {
    let mut report = Report::default();
    check_contents(cli, file, &mut report);
    if report.lines.is_empty() {
        report.add(Status::Ok, FILE, file.display());
    }
    report.finish()
}

const FILE: &str = "file";

fn check_contents(cli: &Cli, file: &Path, report: &mut Report) {
    let global = match read_any_global(file) {
        Ok(global) => global,
        Err(error) => return report.problem(FILE, &error),
    };
    let mut has_limits = false;
    for profile in iter::once(None).chain(global.profiles.enabled().map(Some)) {
        match Configuration::from_global(cli, profile, file) {
            Ok(configuration) => {
                has_limits |= configuration.limits().is_some();
                if let Err(error) = agent::check_text(&configuration) {
                    report.problem("agent", &error);
                }
                check_folders(&configuration, report);
                if let Err(error) = check_memory(configuration.config.memory.value.mib()) {
                    report.problem(RESOURCES, &error);
                }
                let places = match &configuration.profile {
                    // Without a folder for the state, that of the host can decide about it.
                    Some(profile) => places(
                        configuration.built_in,
                        profile.is_own && profile.state.is_none(),
                    ),
                    None => Vec::new(),
                };
                let disks = agent::disks(&configuration);
                let check = |config: &Config| check_config(config, &places, disks);
                check_entries(&configuration.config, &check, report);
            }
            Err(error) => report.problem(FILE, &error),
        }
    }
    let groups = Groups::new(&global.groups, BTreeMap::new(), Path::to_path_buf)
        .with_context(|| format!("cannot use the configuration in {}", file.display()));
    if let Err(error) = groups {
        let status = if has_limits {
            Status::Problem
        } else {
            Status::Warning
        };
        report.add(status, GROUPS, format!("{error:#}"));
    }
}

/// Finds folders that no computer can share with a VM.
fn check_folders(configuration: &Configuration, report: &mut Report) {
    let check = |folder: &Path| hotdesk_folders::check_anywhere(folder, Path::new(ANY_HOME));
    for (name, mount, source) in configuration.config.mounts.active() {
        let result = check(&mount.path);
        if let Err(error) =
            result.with_context(|| format!("cannot use the mount '{name}' in {source}"))
        {
            report.problem("folders", &error);
        }
    }
    if let Some(profile) = &configuration.profile
        && let Some(state) = profile.folder()
        && let Err(error) = check(state).with_context(|| {
            let owner = facts(configuration.built_in).owner;
            format!("cannot use the folder with {owner} state")
        })
    {
        report.problem(&format!("profile {}", profile.name), &error);
    }
}

/// What can be said about these settings without knowing the computer. `places` is what the agent needs, and `disks` are
/// its own.
fn check_config(config: &Config, places: &[Rule], disks: usize) -> Result<()> {
    let variables = Wanted::new(&config.env, CLAIMS)?;
    let variables = variables.find(iter::empty(), &|_, _| Ok(Vec::new()))?;
    let rules = [
        variables.combine(Vec::new()).rules,
        files::places(config, Path::new(ANY_HOME), places.to_vec())?,
        caches::places(config)?,
        hotdesk_extensions::docker::rules(config.docker.enable.value),
        nix(config, None),
    ];
    let plan = Plan::new(rules.concat())?;
    // Every session sees at least the project and what Nix has built.
    check_devices(2, plan.kept().len() + disks)?;
    hotdesk_ssh::check_variables(&plan.variables)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use std::fs;

    fn found(content: &str) -> Vec<(&'static str, String)> {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("config.toml");
        fs::write(&file, content).unwrap();
        let mut report = Report::default();
        check_contents(&Cli::parse_from(["hotdesk", "doctor"]), &file, &mut report);
        let lines = report.lines.into_iter();
        lines.map(|line| (line.status.name(), line.text)).collect()
    }

    #[test]
    fn a_file_is_fine_whatever_this_computer_has() {
        for content in [
            "",
            "dev-shell = \"~/missing#a\"\n[mounts]\na = \"/missing\"\n[env]\nA = { file = \"~/missing\" }\n\
             B = { forward = true }\n[files]\na = \"~/missing\"\nb = \"missing\"\nc = \"/root/.missing\"\n\
             [paste]\nallow = [\"/\", \"~/missing\"]\n[dialogs]\ndelay = 3\n\
             [caches]\na = \"target\"\nb = \"~/.b\"\nc = \"/somewhere/target\"\n\
             d = { path = \"d\", key = \":worktree\" }\ne = { path = \"e\", key = \"work\" }",
            "cpus = 100000\nmemory = \"9999G\"\n[kvm]\nenable = true",
            "[profiles.claude]\npackage = \"/nix/store/00000000000000000000000000000000-missing\"",
            "[project-groups]\na = [\"~/a\", \"/missing\"]\n[profiles.work]\ninherits = \"claude\"\n\
             state = \"/missing\"\nallowed-in = [\"a\"]",
        ] {
            assert_eq!(found(content), [], "{content}");
        }
    }

    #[test]
    fn all_mistakes_in_a_file_are_found_once() {
        let found = found(
            "[env]\nPATH = \"/bin\"\nHOME = \"/\"\nGOOD = \"1\"\n[files]\na = \"/etc/passwd\"\n\
             [files.b]\nsource = \"~/b\"\ntarget = \"b\"\n[caches]\na = \"../a\"\n\
             \"b c\" = \"/somewhere/target\"\n[profiles.work]\ninherits = \"claude\"\ndev-shell = \"nixpkgs#a\"\n\
             [profiles.other]\ninherits = \"claude\"\n[profiles.other.env]\nPATH = \"/bin\"",
        );
        let expected = [
            "'HOME'",
            "'PATH'",
            "the file 'a'",
            "the file 'b'",
            "the cache 'a'",
            "'b c' cannot be the name",
            "profile 'other' cannot be changed",
            "profile 'work' is not usable",
        ];
        assert_eq!(found.len(), expected.len(), "{found:#?}");
        for (line, text) in found.iter().zip(expected) {
            assert!(line.0 == "problem" && line.1.contains(text), "{line:?}");
        }
    }

    #[test]
    fn entries_can_be_wrong_only_together() {
        for content in [
            "[files]\na = { source = \"/a\", target = \"~/a\" }\nb = { source = \"/b\", target = \"~/a/b\" }",
            "[caches]\na = \"a\"\nb = \"a/b\"",
            "[files]\na = \"~/a/b\"\n[caches]\na = \"~/a\"",
        ] {
            let found = found(content);
            assert_eq!(found.len(), 1, "{found:?}");
        }
    }

    #[test]
    fn a_cache_in_the_way_of_an_extension_says_what_to_do() {
        let cargo = |caches: &str| found(&format!("[cargo]\nenable = true\n[caches]\n{caches}"));
        for (own, name) in [
            ("a = \"target\"", "cargo-target"),
            ("a = \"target/debug\"", "cargo-target"),
            // It is in the way of two.
            ("a = \"~/.cargo\"\ncargo-git = false", "cargo-registry"),
        ] {
            let found = cargo(own);
            assert_eq!(found.len(), 1, "{found:?}");
            for part in ["remove 'a' in /", &format!("'{name} = false'"), "[cargo]"] {
                assert!(found[0].1.contains(part), "{part}: {found:?}");
            }
            assert_eq!(cargo(&format!("{own}\n{name} = false")), []);
        }
        assert_eq!(
            cargo("cargo-target = \"backend/target\"\na = \"target\""),
            []
        );
        let found = cargo("[files]\na = \"~/.cargo/registry/a\"");
        assert!(found[0].1.contains("'cargo-registry = false'"), "{found:?}");
    }

    #[test]
    fn some_things_are_wrong_on_every_computer() {
        let content = |line: &str| {
            format!(
                "{line}\n[profiles.work]\ninherits = \"claude\"\n[profiles.other]\ninherits = \"claude\"\n"
            )
        };
        for line in [
            "memory = \"64M\"",
            "[mounts]\na = \"~\"",
            "[mounts]\na = \"/\"",
            "[mounts]\na = { path = \"/etc\", read-only = true }",
            "[mounts]\na = \"/home\"",
            "[files]\na = \"~/.claude\"",
            "[files]\na = \"~/.claude/settings.json\"",
            "[files]\na = \"~/.claude.json\"",
            "[caches]\na = \"~/.claude/b\"",
            "[files]\na = \"~/.gemini\"",
            "[files]\na = \"~/.gemini/config/a\"",
            "[files]\na = \"~/.hotdesk/.gemini/a\"",
            "[caches]\na = \"~/.gemini/b\"",
            "[caches]\na = \"/x/../y\"",
            "[caches]\na = \"/x/.git\"",
            "[caches]\na = { path = \"a\", key = \":all\" }",
            "[profiles.claude]\npackage = \"/usr\"",
        ] {
            let found = found(&content(line));
            assert!(
                found.len() == 1 && found[0].0 == "problem",
                "{line}: {found:?}"
            );
        }
        for line in [
            "[mounts]\na = \"~/.config/a\"\n[profiles.a]\ninherits = \"claude\"\nstate = \"~/.claude\"",
            "[profiles.a]\ninherits = \"claude\"\nstate = \"~/.local/state/claude/a\"",
            // Could be links to other places
            "[mounts]\na = \"/etc/a\"\nb = \"/tmp\"\nc = \"/home/agent/a\"",
            // Fine in a shell without a profile, and for a profile with its state somewhere else
            "[profiles.a]\ninherits = \"claude\"\nstate = \"~/a\"\nfiles.a = \"~/.claude.json\"",
            "[caches]\na = \"~/.claude-other\"",
        ] {
            assert_eq!(found(line), [], "{line}");
        }
        for state in ["~", "/", "/etc"] {
            let found = found(&format!(
                "[profiles.a]\ninherits = \"claude\"\nstate = \"{state}\""
            ));
            assert!(
                found.len() == 1 && found[0].1.contains("Claude's state"),
                "{found:?}"
            );
        }
    }

    #[test]
    fn too_many_entries_are_one_mistake() {
        let variables: Vec<_> = (0..1010)
            .map(|number| format!("V{number} = \"x\""))
            .collect();
        let variables = variables.join(
            "
",
        );
        let found = found(&format!("[env]\n{variables}\n[files]\na = \"/etc/a\"\n"));
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].1.contains("the file 'a'") && found[1].1.contains("1010 environment"));
    }

    #[test]
    fn there_can_be_too_many_keys() {
        let content = |count: usize| {
            let caches = (0..count).map(|number| {
                format!("c{number} = {{ path = \"c{number}\", key = \"key{number}\" }}\n")
            });
            format!("[caches]\n{}", caches.collect::<String>())
        };
        assert_eq!(found(&content(19)), []);
        let found = found(&content(20));
        assert!(
            found.len() == 1 && found[0].1.contains("at most 22"),
            "{found:?}"
        );
        // Without an agent, there is one more disk.
        let without = "\n[profiles.claude]\nenable = false\n[profiles.antigravity]\nenable = false";
        assert_eq!(self::found(&(content(20) + without)), []);
    }

    #[test]
    fn only_the_text_counts() {
        let folder = tempfile::tempdir().unwrap();
        let place = |name| folder.path().join(name).display().to_string();
        fs::write(place("file"), "").unwrap();
        std::os::unix::fs::symlink("/etc", place("link")).unwrap();
        for name in ["file", "link"] {
            let place = place(name);
            let content = format!(
                "[mounts]\na = \"{place}\"\n[caches]\na = \"{place}\"\nb = \"{place}-b/c\"\n[files]\n\
                 a = {{ source = \"{place}\", target = \"~/a\" }}\n[env]\nA = {{ file = \"{place}\" }}\n\
                 [project-groups]\na = [\"{place}\"]\n[profiles.a]\ninherits = \"claude\"\n\
                 state = \"{place}\"\nallowed-in = [\"a\"]\ndev-shell = \"{place}#a\""
            );
            assert_eq!(found(&content), [], "{content}");
        }
    }

    #[test]
    fn a_mistake_has_its_line() {
        for (content, text) in [
            ("[env]\nA = 1", "line 2"),
            (
                "[profiles.a]\ninherits = \"b\"",
                "'b', which does not exist",
            ),
            (
                "[profiles.doctor]\ninherits = \"claude\"",
                "that is a command",
            ),
        ] {
            let found = found(content);
            assert!(found[0].1.contains(text), "{found:?}");
        }
    }

    #[test]
    fn groups_only_matter_with_limits() {
        let groups = "[project-groups]\na = [\"~/a\"]\nb = [\"~/a\"]\n";
        assert_eq!(found(groups)[0].0, "warning");
        let limited = "[profiles.work]\ninherits = \"claude\"\nallowed-in = [\"a\"]";
        assert_eq!(found(&format!("{groups}{limited}"))[0].0, "problem");
    }
}
