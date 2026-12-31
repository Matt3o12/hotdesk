//! What to tell the user about variables of agents that a session does not get.

use std::ffi::OsString;

use hotdesk_config::{Source, Switch, Variable};

use super::Configuration;
use crate::known_agents::{decides, overlaps};

impl Configuration {
    /// Which variables of the agent a session does not get, although the user may expect them.
    pub fn notices(&self, read: &dyn Fn(&str) -> Option<OsString>) -> Vec<String> {
        // Somebody who uses several agents has their variables in the section for all sessions. That is no mistake.
        let is_told = |source: &Source| match source {
            Source::Profile { .. } => true,
            Source::File(_) => {
                self.profile.is_none() || !self.uses_others || self.files.project.contains(source)
            }
            _ => self.profile.is_none(),
        };
        let left_out = self.left_out.iter().filter(|(_, source)| is_told(source));
        let left_out: Vec<_> = left_out.map(|(name, _)| name.as_str()).collect();
        let left_out = (!left_out.is_empty()).then(|| {
            let names = left_out.join(", ");
            match &self.profile {
                Some(profile) => format!(
                    "the profile '{}' does not get {names}, which belongs to another agent than {}. If something else \
                     in the VM needs the value, set it under a name of your own",
                    profile.name, self.built_in
                ),
                None => format!(
                    "a shell without a profile does not get {names}. '--profile NAME' chooses one"
                ),
            }
        });
        let notices = left_out.into_iter().chain(self.missing(read));
        notices.chain(self.without_effect()).collect()
    }

    /// What to say if the user's own profile passes on variables that the host does not have. The agent could
    /// use another account then, or another address.
    fn missing(&self, read: &dyn Fn(&str) -> Option<OsString>) -> Option<String> {
        let profile = &self.own_profile()?.name;
        let env = self.config.env.0.iter();
        let missing: Vec<_> = env
            .filter(|(name, setting)| {
                matches!(setting.value, Switch(Some(Variable::Forward)))
                    && !name.contains('*')
                    && (matches!(setting.source, Source::Profile { .. })
                        || decides(self.built_in, name))
                    && read(name).is_none_or(|value| value.is_empty())
            })
            .map(|(name, _)| name.as_str())
            .collect();
        (!missing.is_empty()).then(|| {
            format!(
                "the profile '{profile}' passes on {}, but this is missing or empty on the host",
                missing.join(", ")
            )
        })
    }

    /// What to say if the user's own profile has a pattern that looks as if it passed on the agent's variables. A `*`
    /// for all sessions is probably about something else.
    fn without_effect(&self) -> Option<String> {
        let profile = &self.own_profile()?.name;
        let env = self.config.env.0.iter();
        let patterns: Vec<_> = env
            .filter(|(name, setting)| {
                matches!(setting.value, Switch(Some(Variable::Forward)))
                    && name.contains('*')
                    && (*name != "*" || matches!(setting.source, Source::Profile { .. }))
                    && overlaps(self.built_in, name)
            })
            .map(|(name, _)| format!("'{name}'"))
            .collect();
        (!patterns.is_empty()).then(|| {
            format!(
                "{} does not pass on the agent's variables to the profile '{profile}'. Each of them has to be named",
                patterns.join(", ")
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::Files;
    use super::*;
    use crate::{cli::Cli, project_files::ProjectFiles};
    use clap::Parser;
    use std::{fs, path::Path};

    #[test]
    fn a_variable_of_an_agent_that_nobody_uses_is_mentioned() {
        let folder = tempfile::tempdir().unwrap();
        let global = folder.path().join("global.toml");
        let told = |more: &str| {
            fs::write(&global, format!("[env]\nGEMINI_API_KEY = \"g\"\n{more}")).unwrap();
            let files = Files {
                global: global.clone(),
                folder: folder.path().to_owned(),
                has_global: true,
                project: ProjectFiles::default(),
            };
            let cli = Cli::parse_from(["hotdesk", "claude"]);
            let profile = Some(("claude", true));
            let found = Configuration::from_files(&cli, profile, files, folder.path());
            found.unwrap().notices(&|_| None)
        };
        let notices = told("");
        assert_eq!(notices.len(), 1);
        assert!(
            notices[0].contains("GEMINI_API_KEY, which belongs")
                && notices[0].contains("a name of your own"),
            "{notices:?}"
        );
        assert_eq!(told("[profiles.antigravity]\nenable = false").len(), 1);
        for used in [
            "[profiles.antigravity]\nmemory = \"5G\"",
            "[profiles.google]\ninherits = \"antigravity\"",
        ] {
            assert_eq!(told(used), [""; 0], "{used}");
        }
        // The desktop app has the same folder.
        let state = folder.path().join(".gemini");
        fs::create_dir(&state).unwrap();
        assert_eq!(told("").len(), 1);
        fs::create_dir(state.join("antigravity-cli")).unwrap();
        assert_eq!(told(""), [""; 0]);
    }

    #[test]
    fn a_pattern_does_not_cover_the_variables_of_the_agent() {
        let folder = tempfile::tempdir().unwrap();
        let global = folder.path().join("global.toml");
        for (section, pattern, is_told) in [
            ("profiles.work.env", "ANTHROPIC_*", true),
            ("profiles.work.env", "ANTHROPIC*", true),
            ("profiles.work.env", "*", true),
            ("profiles.work.env", "MY_*", false),
            ("env", "ANTHROPIC_*", true),
            ("env", "*", false),
        ] {
            let text = format!(
                "[profiles.work]\ninherits = \"claude\"\n[{section}]\n\"{pattern}\" = {{ forward = true }}"
            );
            fs::write(&global, text).unwrap();
            let notices = |profile| {
                let files = Files {
                    global: global.clone(),
                    folder: folder.path().to_owned(),
                    has_global: true,
                    project: ProjectFiles::default(),
                };
                let cli = Cli::parse_from(["hotdesk", profile]);
                let home = Path::new("/home/me");
                let configuration =
                    Configuration::from_files(&cli, Some((profile, true)), files, home);
                configuration.unwrap().notices(&|_| None)
            };
            let expected = format!(
                "'{pattern}' does not pass on the agent's variables to the profile 'work'. Each of them has to be named"
            );
            let expected: Vec<_> = is_told.then_some(expected).into_iter().collect();
            assert_eq!(notices("work"), expected, "{section} {pattern}");
            assert_eq!(notices("claude"), [""; 0], "{section} {pattern}");
        }
    }
}
