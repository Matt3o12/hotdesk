//! The command that shows the settings for a session here, and where each one comes from.

use std::{
    io::{Write, stdout},
    path::Path,
};

use anyhow::Result;
use hotdesk_config::{Agent, Instructions, Limits, Setting, StateChoice};
use hotdesk_notice::{notice, printable};

use super::{ADD_DIR, Configuration, Files, global::describe_global};
use crate::{accept::Described, cli::Cli, dev_shell::origin, known_agents::Located};

/// Works everywhere, and without anything that a VM needs.
pub fn command(cli: &Cli, home: &Path) -> Result<()> {
    let configuration = Configuration::load(cli, home)?;
    let accepted = Described::new(configuration.project(), home).map(|described| described.text);
    let accepted = or_nothing(accepted);
    let origin = or_nothing(origin(
        &configuration.dev_shell,
        &hotdesk_places::cache(home)?,
    ));
    let origin = origin.map(|origin| origin.to_string());
    let shown = configuration.show(accepted.as_deref(), origin.as_deref(), home)?;
    stdout().write_all(shown.as_bytes())?;
    Ok(())
}

/// Mentions a mistake. The settings are still worth seeing.
fn or_nothing<T>(result: Result<Option<T>>) -> Option<T> {
    result.unwrap_or_else(|error| {
        notice(format!("{error:#}"));
        None
    })
}

impl Configuration {
    /// What is the same for all sessions
    fn show_global(&self) -> [String; 3] {
        let Setting { value, source } = &self.default_profile;
        let name = value.as_deref().unwrap_or("none");
        let default = format!("# Default profile: {name} ({source})");
        let Setting { value, source } = &self.image_updates;
        let updates = if *value { "daily" } else { "switched off" };
        let updates = format!("# Updates of the VM's system: {updates} ({source})");
        let Setting { value, source } = &self.return_memory;
        let memory = format!("# Return memory to this computer: {value} ({source})");
        [default, updates, memory]
    }

    /// The settings and their sources, as text for a terminal. Reads nothing that they name. `accepted` is about the files of
    /// the project, and `origin` about where the dev shell comes from.
    pub fn show(
        &self,
        accepted: Option<&str>,
        origin: Option<&str>,
        home: &Path,
    ) -> Result<String> {
        let Files {
            global,
            has_global,
            project,
            ..
        } = &self.files;
        let mut lines = vec![
            format!("# Global file: {}", describe_global(global, *has_global)),
            format!("# Project files: {}", project.describe()),
            match &self.profile {
                Some(profile) => format!("# Profile: {}", profile.name),
                None => "# Profile: none, as for 'hotdesk shell'. --profile chooses one".to_owned(),
            },
        ];
        if let Some(accepted) = accepted {
            lines.insert(2, format!("# The project files are {accepted}"));
        }
        if let Some(profile) = &self.profile {
            let uses_host = !profile.is_own;
            let state = Located::new(self.built_in, home, profile.folder(), uses_host)?;
            lines.push(format!("# Agent: {}", self.built_in));
            lines.push(match &profile.state {
                None | Some(StateChoice::Folder(_)) => format!(
                    "# Folder with the agent's state: {}",
                    state.folder().display()
                ),
                Some(StateChoice::Shared(key)) => format!(
                    "# The agent's state: {key}, only for VMs, with settings from {}",
                    state.folder().display()
                ),
                Some(StateChoice::Ephemeral) => format!(
                    "# The agent's state: lost at the end, with settings from {}",
                    state.folder().display()
                ),
            });
            lines.push(match &profile.instructions {
                None => "# Global instructions: those of the host".to_owned(),
                Some(Instructions::File(file)) => {
                    format!("# Global instructions: {}", file.display())
                }
                Some(Instructions::Nothing) => "# Global instructions: none".to_owned(),
            });
            lines.push(format!(
                "# The agent's variables from the host: {}",
                if uses_host {
                    "passed on"
                } else {
                    "only those that are named below"
                }
            ));
        }
        lines.push(match &self.agent {
            Some((Agent::Package(package), source)) => {
                format!("# Package of the agent: {} ({source})", package.display())
            }
            Some((Agent::Version(version), source)) => {
                format!("# Version of the agent: {version} ({source})")
            }
            None => "# Version of the agent: none, because there is no default profile".to_owned(),
        });
        lines.extend(self.show_global());
        if let Some(origin) = origin {
            lines.push(format!("# The dev shell comes from {origin}"));
        }
        if let Some(Limits { allowed_in, ask_in }) = self.limits() {
            for (name, groups) in [("allowed-in", allowed_in), ("ask-in", ask_in)] {
                if !groups.is_empty() {
                    lines.push(format!("# Limited by {name}: {}", groups.join(", ")));
                }
            }
        }
        if !self.left_out.is_empty() {
            let reason = match &self.profile {
                Some(_) => "Only for another agent",
                None => "Only with a profile",
            };
            let names = self.left_out.iter().map(|(name, _)| name.as_str());
            let names: Vec<_> = names.collect();
            lines.push(format!("# {reason}: {}", names.join(", ")));
        }
        // They have no name.
        for option in self.added.iter().filter(|added| added.origin.is_none()) {
            let access = if option.read_only {
                "read-only"
            } else {
                "writable"
            };
            lines.push(format!("# {ADD_DIR}: {}, {access}", option.path.display()));
        }
        let lines: Vec<_> = lines.iter().map(|line| printable(line)).collect();
        Ok(format!("{}\n\n{}", lines.join("\n"), self.config.show()))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::configuration;
    use super::*;
    use std::fs;

    #[test]
    fn the_settings_are_shown_without_control_characters() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("a\n\x1b[2J");
        fs::create_dir(&root).unwrap();
        let options = ["--memory", "3G", "--add-dir", "/b\x07:ro"];
        let shown = configuration(&root, "cpus = 3\n[mounts]\nnotes = \"/c\"", &options)
            .show(None, None, Path::new("/home/me"))
            .unwrap();
        assert!(!shown.contains(['\x1b', '\x07']), "{shown:?}");
        for line in [
            "# Global file: none, there is no",
            "# Project files: ",
            "# --add-dir: /b\\u{7}, read-only",
            "memory = \"3G\"  # --memory",
            "cpus = 3  # ",
            "notes = { path = \"/c\"",
        ] {
            let found = shown
                .lines()
                .filter(|other| other.starts_with(line))
                .count();
            assert_eq!(found, 1, "{line}\n{shown}");
        }
    }
}
