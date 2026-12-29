//! Which editor the user has on the host.

use std::{env, ffi::OsString, path::PathBuf};

use hotdesk_config::Config;
use hotdesk_editor::Shortcut;
use hotdesk_session::Editing;

use crate::settings::Settings;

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

/// The command for a shell. `host` is the environment of the host.
pub fn command(config: &Config, host: impl Fn(&str) -> Option<OsString>) -> Option<String> {
    if !config.editor.enable.value {
        return None;
    }
    let own = config.editor.command.value.clone();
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
}
