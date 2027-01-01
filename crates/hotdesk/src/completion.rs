//! Completes the command line for bash, fish and zsh. The shell runs hotdesk for this each time, because only the
//! configuration says which profiles there are.

use std::{collections::BTreeSet, env, ffi::OsString, path::Path};

use anyhow::Result;
use clap::{Arg, Command, CommandFactory, ValueHint, builder::PossibleValuesParser};
use clap_complete::{
    CompleteEnv,
    env::{Bash, Fish, Shells, Zsh},
};
use hotdesk_config::Global;
use hotdesk_states::States;
use hotdesk_stored::Owner;

use crate::{
    caches::caches_in,
    cli::{BASH, Cli, SHELL, is_command, shared_state, takes_profile},
    configuration::read_global,
    log, settings,
};

/// Contains the name of the shell that wants to complete something, or to know how that works.
const VARIABLE: &str = "HOTDESK_COMPLETE";

/// Answers the shell, if it has started hotdesk. Then there is nothing else to do.
pub fn answer() -> clap::error::Result<bool> {
    let words: Vec<_> = env::args_os().collect();
    // Nobody wants to read about mistakes in a file while typing.
    let global = || {
        let home = settings::home().ok()?;
        read_global(&home).ok()
    };
    let existing = || {
        let cache = hotdesk_places::cache(&settings::home().ok()?).ok()?;
        let sessions = hotdesk_session::running(&cache).sessions.into_iter();
        let state = hotdesk_places::state(&settings::home().ok()?).ok()?;
        let sessions: Vec<_> = sessions.map(|contact| contact.session.name).collect();
        // Those that run may have none.
        let logs = [log::names(&settings::log(&state)), sessions.clone()].concat();
        Some(Existing {
            logs: BTreeSet::from_iter(logs).into_iter().collect(),
            states: with_state(&settings::states(&state)).unwrap_or_default(),
            caches: with_caches(&cache).unwrap_or_default(),
            sessions,
        })
    };
    CompleteEnv::with_factory(|| {
        command(
            &global().unwrap_or_default(),
            &existing().unwrap_or_default(),
            &words,
        )
    })
    .var(VARIABLE)
    .shells(Shells(&[&Bash, &Fish, &Zsh]))
    // Found through PATH, so that the script also fits the next version.
    .completer("hotdesk")
    .try_complete(words.clone(), env::current_dir().ok().as_deref())
}

/// What hotdesk has stored, as far as somebody can name it.
#[derive(Default)]
struct Existing {
    caches: Owners,
    /// The same for the states of agents
    states: Owners,
    /// The names of those that run
    sessions: Vec<String>,
    /// The names of all with a log
    logs: Vec<String>,
}

/// Who has something of one kind, apart from projects
#[derive(Default)]
struct Owners {
    keys: Vec<String>,
    profiles: Vec<String>,
}

impl FromIterator<Owner> for Owners {
    fn from_iter<T: IntoIterator<Item = Owner>>(owners: T) -> Self {
        let mut found = Self::default();
        for owner in owners {
            match owner {
                Owner::Key(key) => found.keys.push(key),
                Owner::Profile(name) => found.profiles.push(name),
                _ => {}
            }
        }
        // Several agents can have a state with the same one.
        found.keys.dedup();
        found
    }
}

fn with_caches(cache: &Path) -> Result<Owners> {
    let saved = caches_in(cache).list()?.into_iter();
    let saved = saved.filter(|saved| saved.space.is_some());
    Ok(saved.map(|saved| saved.owner).collect())
}

/// `folder` is the one with all states.
fn with_state(folder: &Path) -> Result<Owners> {
    let places = States::new(folder.to_owned()).places()?;
    let owners = places.into_iter().map(|place| place.owner);
    // Only a folder that hotdesk has not written can have another key, and the command refuses that.
    let is_possible =
        |owner: &Owner| !matches!(owner, Owner::Key(key) if shared_state(key).is_err());
    Ok(owners.filter(is_possible).collect())
}

/// The command line with everything that is possible for this user.
fn command(global: &Global, existing: &Existing, words: &[OsString]) -> Command {
    let sessions = &existing.sessions;
    // hotdesk refuses a profile with the name of a command when it is used.
    let profiles = global.profiles.enabled().filter(|name| !is_command(name));
    let profiles: BTreeSet<_> = profiles.collect();
    let aliases = global.profiles.aliases();
    let aliases = aliases.filter(|(alias, name)| profiles.contains(name) && !is_command(alias));
    let aliases: BTreeSet<_> = aliases.map(|(alias, _)| alias).collect();
    let profiles = profiles.iter().chain(&aliases);
    let profiles: Vec<_> = profiles.map(ToString::to_string).collect();
    let groups: Vec<_> = global.groups.keys().cloned().collect();
    // Another option can also have one of these words as its value, but then only a suggestion is wrong.
    let has_profile = words
        .iter()
        .any(|word| word == "--profile" || word.as_encoded_bytes().starts_with(b"--profile="));

    let one_of = |id: &'static str, values: &[String]| {
        let values = values.to_vec();
        move |arg: Arg| {
            if arg.get_id() == id {
                arg.value_parser(PossibleValuesParser::new(values.clone()))
            } else {
                arg
            }
        }
    };
    let mut command = Cli::command()
        .mut_args(one_of("profile", &profiles))
        .mut_subcommand("projects", |projects| {
            projects.mut_subcommand("set", |set| set.mut_args(one_of("group", &groups)))
        })
        .mut_subcommand("exec", |exec| exec.mut_args(one_of("vm", sessions)))
        .mut_subcommand("forward", |forward| {
            forward.mut_args(one_of("vm", sessions))
        })
        .mut_subcommand("log", |log| log.mut_args(one_of("vm", &existing.logs)))
        .mut_subcommand("storage", |storage| {
            storage.mut_subcommand("delete", |delete| {
                delete
                    .mut_args(one_of("key", &existing.caches.keys))
                    .mut_args(one_of("profile", &existing.caches.profiles))
            })
        })
        .mut_subcommand("state", |state| {
            state.mut_subcommand("delete", |delete| {
                delete
                    .mut_args(one_of("key", &existing.states.keys))
                    .mut_args(one_of("profile", &existing.states.profiles))
            })
        })
        // The help lists them in another way.
        .mut_subcommands(|command| command.hide(false))
        .subcommand(
            with_arguments(SHELL.to_owned())
                .alias(BASH)
                .about("Open a shell instead of an agent, or run a command"),
        );
    if has_profile {
        command = command.mut_subcommands(|command| {
            let is_hidden = !takes_profile(command.get_name());
            command.hide(is_hidden)
        });
    } else {
        let profiles = profiles.into_iter().map(|name| {
            let about = format!("Start the profile {name}");
            with_arguments(name).about(about)
        });
        command = command.subcommands(profiles);
    }
    command
}

/// What follows is for another program. It is often a file.
fn with_arguments(name: String) -> Command {
    let arguments = Arg::new("arguments")
        .num_args(0..)
        .trailing_var_arg(true)
        .allow_hyphen_values(true)
        .value_hint(ValueHint::AnyPath);
    Command::new(name).disable_help_flag(true).arg(arguments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap_complete::engine::complete;
    use std::fs;

    /// What is possible for the last word.
    fn completed(words: &[&str]) -> Vec<String> {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("config.toml");
        fs::write(
            &file,
            "[project-groups]\nclient = []\nown = []\n[profiles.claude]\nenable = false\n\
             [profiles.work]\ninherits = \"claude\"\naliases = [\"daily\"]\n[profiles.private]\ninherits = \"claude\"\n\
             [profiles.storage]\ninherits = \"claude\"",
        )
        .unwrap();
        fs::write(folder.path().join("a-file"), "").unwrap();
        fs::create_dir(folder.path().join("a-folder")).unwrap();
        let global = Global::read(&file, folder.path(), Path::new("/")).unwrap();
        let words: Vec<_> = ["hotdesk"]
            .iter()
            .chain(words)
            .map(OsString::from)
            .collect();
        let names = |names: [&str; 2]| names.map(ToOwned::to_owned).into();
        let existing = Existing {
            caches: Owners {
                keys: names([":global", "team"]),
                profiles: names(["shell", "work"]),
            },
            states: Owners {
                keys: vec![":global".to_owned()],
                profiles: names(["private", "work"]),
            },
            sessions: names(["api", "main"]),
            logs: names(["main", "old"]),
        };
        let mut command = command(&global, &existing, &words);
        let last = words.len() - 1;
        let found = complete(&mut command, words, last, Some(folder.path())).unwrap();
        let mut found: Vec<_> = found
            .iter()
            .map(|candidate| candidate.get_value().to_string_lossy().into_owned())
            .filter(|word| !word.starts_with('-'))
            .collect();
        found.sort();
        found
    }

    #[test]
    fn the_definition_is_valid() {
        for words in [&[] as &[OsString], &["--profile".into()]] {
            command(&Global::default(), &Existing::default(), words).debug_assert();
        }
    }

    #[test]
    fn only_states_that_the_command_accepts_are_offered() {
        let folder = tempfile::tempdir().unwrap();
        for owner in [
            Owner::Key(":global".to_owned()),
            Owner::Key("team".to_owned()),
            Owner::Profile("work".to_owned()),
        ] {
            let name = hotdesk_stored::name(&[b"claude\0", &owner.text()[..]].concat());
            let state = folder.path().join(name);
            fs::create_dir_all(state.join("content")).unwrap();
            fs::write(state.join("agent"), "claude").unwrap();
            owner.write(&state).unwrap();
        }
        let found = with_state(folder.path()).unwrap();
        assert_eq!(
            (found.keys, found.profiles),
            (vec![":global".to_owned()], vec!["work".to_owned()])
        );
    }

    #[test]
    fn profiles_and_commands_come_first() {
        let commands = [
            "agy",
            "antigravity",
            "config",
            "daily",
            "doctor",
            "exec",
            "forward",
            "list",
            "log",
            "private",
            "projects",
            "shell",
            "state",
            "storage",
            "update",
            "work",
        ];
        assert_eq!(completed(&[""]), commands);
        assert_eq!(completed(&["--memory", "2G", ""]), commands);
        assert_eq!(completed(&["wo"]), ["work"]);
        assert_eq!(completed(&["cl"]), [""; 0]);
    }

    #[test]
    fn a_profile_can_be_an_option() {
        assert_eq!(
            completed(&["--profile", ""]),
            ["agy", "antigravity", "daily", "private", "work"]
        );
        assert_eq!(completed(&["--profile", "w"]), ["work"]);
        assert_eq!(completed(&["--profile", "work", ""]), ["config", "shell"]);
        assert_eq!(completed(&["--profile=work", "s"]), ["shell"]);
    }

    #[test]
    fn a_new_name_cannot_be_completed() {
        for start in ["", "a", "w"] {
            assert_eq!(completed(&["--name", start]), [""; 0]);
        }
        assert_eq!(completed(&["--name", "a", "w"]), ["work"]);
    }

    #[test]
    fn commands_have_their_own_words() {
        assert_eq!(completed(&["projects", "set", ""]), ["client", "own"]);
        assert_eq!(completed(&["projects", "f"]), ["forget"]);
        assert_eq!(completed(&["storage", ""]), ["cleanup", "delete", "list"]);
        assert_eq!(completed(&["projects", "l"]), ["list"]);
        for command in ["exec", "forward"] {
            assert_eq!(completed(&[command, "--vm", ""]), ["api", "main"]);
        }
        assert_eq!(completed(&["log", "--vm", ""]), ["main", "old"]);
        assert_eq!(completed(&["log", "l"]), ["list"]);
        assert_eq!(completed(&["exec", "cat", "a"]), ["a-file", "a-folder/"]);
        assert_eq!(
            completed(&["storage", "cleanup", "--only", ""]),
            ["caches", "dev-shells", "docker", "nix-builds"]
        );
        assert_eq!(
            completed(&["storage", "delete", "--key", ""]),
            [":global", "team"]
        );
        assert_eq!(completed(&["storage", "delete", "--key", ":"]), [":global"]);
        assert_eq!(
            completed(&["storage", "delete", "--profile", ""]),
            ["shell", "work"]
        );
        assert_eq!(
            completed(&["state", "delete", "--profile", ""]),
            ["private", "work"]
        );
        assert_eq!(completed(&["state", "delete", "--key", ""]), [":global"]);
        assert_eq!(
            completed(&["doctor", "--config", "a"]),
            ["a-file", "a-folder/"]
        );
        for folder in [
            &["storage", "delete", "--project", "a"] as &[&str],
            &["storage", "cleanup", "--project", "a"],
            &["state", "delete", "--project", "a"],
            &["projects", "set", "own", "a"],
            &["projects", "forget", "a"],
            &["--add-dir", "a"],
        ] {
            assert_eq!(completed(folder), ["a-folder/"], "{folder:?}");
        }
    }

    #[test]
    fn everything_after_a_profile_belongs_to_the_agent() {
        for start in ["work", "daily", "shell", "bash"] {
            for words in [&[start, "a"] as &[&str], &[start, "--memory", "a"]] {
                assert_eq!(completed(words), ["a-file", "a-folder/"], "{words:?}");
            }
            assert_eq!(completed(&[start, "wo"]), [""; 0]);
        }
    }
}
