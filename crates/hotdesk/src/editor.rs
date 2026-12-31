//! Which editor the user has on the host.

use std::{env, ffi::OsString, path::PathBuf};

use hotdesk_config::Config;
use hotdesk_editor::Shortcut;
use hotdesk_rules::{Rule, line};
use hotdesk_session::Editing;

use crate::settings::Settings;

/// This program in the VM asks the host to open a file, see nix/vm-image/default.nix.
const PROGRAM: &str = "/usr/lib/hotdesk/hotdesk-editor";

/// Gets a link to that program for each command that it replaces. This folder comes before the programs of the VM, and
/// after those of the dev shell.
const COMMANDS: &str = "/usr/local/bin";

/// What is already there stays, such as wl-paste, and the agent replaces a link with its name later.
const LINK: &str = "link_editor() { ln -s \"$1\" \"$2\" 2> /dev/null || true; }\n";

/// Where the files are that the user edits. Those stay whose changes were not sent back to the VM.
pub fn copies(settings: &Settings) -> PathBuf {
    settings.state.join("editor")
}

/// Nothing if the user does not want it or has no editor.
pub fn editing(
    config: &Config,
    shortcut: Option<Shortcut>,
    settings: &Settings,
) -> Option<Editing> {
    Some(Editing {
        command: command(config, |name| env::var_os(name))?,
        folder: copies(settings),
        shortcut,
        delay: config.dialogs.delay.value.duration(),
    })
}

/// What programs in the VM need to find the editor of the user. `host` is the environment of the host.
pub fn rules(config: &Config, host: impl Fn(&str) -> Option<OsString>) -> Vec<Rule> {
    if command(config, host).is_none() {
        return Vec::new();
    }
    let mut rules = vec![Rule::Variable("EDITOR".to_owned(), PROGRAM.into())];
    let names = &config.editor.replace.value;
    if !names.is_empty() {
        let links = names
            .iter()
            .map(|name| line("link_editor", &[PROGRAM, &format!("{COMMANDS}/{name}")]));
        rules.push(Rule::Script(LINK.to_owned() + &links.collect::<String>()));
    }
    rules
}

/// The command for a shell. `host` is the environment of the host.
pub fn command(config: &Config, host: impl Fn(&str) -> Option<OsString>) -> Option<String> {
    if !config.editor.enable.value {
        return None;
    }
    let own = config.editor.command.as_ref();
    let own = own.map(|command| command.value.clone());
    own.or_else(|| {
        let mut commands = ["VISUAL", "EDITOR"]
            .into_iter()
            .filter_map(|name| host(name)?.into_string().ok());
        commands.find(|command| !command.trim().is_empty())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_config::{Layer, Source};

    #[test]
    fn the_configuration_wins_over_the_host() {
        let command = |content: &str, host: &[(&str, &str)]| {
            let mut config = Config::default();
            config.apply(Layer::parse(content).unwrap(), &Source::Default);
            super::command(&config, |wanted| {
                let mut host = host.iter();
                let (_, value) = host.find(|(name, _)| *name == wanted)?;
                Some(value.into())
            })
        };
        let both = [("EDITOR", "vi"), ("VISUAL", "code --wait")];
        assert_eq!(command("", &both).unwrap(), "code --wait");
        assert_eq!(command("", &both[..1]).unwrap(), "vi");
        let empty = [("EDITOR", "vi"), ("VISUAL", "")];
        assert_eq!(command("", &empty).unwrap(), "vi");
        assert_eq!(command("", &[]), None);
        let own = "[editor]\ncommand = 'nano -w'";
        assert_eq!(command(own, &both).unwrap(), "nano -w");
        assert_eq!(command(own, &[]).unwrap(), "nano -w");
        let off = format!("{own}\nenable = false");
        assert_eq!(command(&off, &both), None);
    }

    #[test]
    fn what_the_vm_gets() {
        let rules = |content: &str, host: Option<&str>| {
            let mut config = Config::default();
            config.apply(Layer::parse(content).unwrap(), &Source::Default);
            super::rules(&config, |_| host.map(OsString::from))
        };
        let links = |rules: &[Rule]| {
            let scripts = rules.iter().map(|rule| match rule {
                Rule::Script(script) => script.matches("\nlink_editor ").count(),
                _ => 0,
            });
            scripts.sum::<usize>()
        };
        let found = rules("", Some("vi"));
        assert_eq!((found.len(), links(&found)), (2, 3));
        let found = rules("[editor]\nreplace = ['nvim']", Some("vi"));
        assert_eq!((found.len(), links(&found)), (2, 1));
        // Only the variable
        assert_eq!(rules("[editor]\nreplace = []", Some("vi")).len(), 1);
        assert_eq!(rules("[editor]\nenable = false", Some("vi")), []);
        assert_eq!(rules("", None), []);
    }
}
