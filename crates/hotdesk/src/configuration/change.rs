//! What the files of a project change about its sessions, for the question whether the user accepts them.

use std::{env, path::PathBuf};

use anyhow::{Error, Result};
use hotdesk_access::{Change, Session};
use hotdesk_config::{BuiltIn, Config, Source, Written};
use hotdesk_variables::Wanted;

use super::{Configuration, Other, leave_out_agents};
use crate::{
    inputs::from_host,
    known_agents::{CLAIMS, facts},
};

impl Configuration {
    /// What a session gets with these settings of the project, compared with earlier ones. The user's answer also counts for
    /// other profiles, so this includes what only sessions with those of the built-in agents get. Variables and options do
    /// not count, because they are not about the project. Fails if a variable cannot be set, because no session would start.
    pub fn change(&self, earlier: Option<&Written>, settings: &Written) -> Result<Change> {
        // Knows the file, unlike what follows.
        Wanted::new(&self.config.env, CLAIMS)?;
        let profile = self.profile.as_ref();
        let agent = profile.map(|profile| (self.built_in, !profile.is_own));
        let (mut change, _) = self.change_with(&self.general, agent, earlier, settings);
        let (mut others, mut unknown) = (Vec::new(), Vec::new());
        for Other {
            agent,
            general,
            mistake,
        } in &self.others
        {
            let agent_and_host = Some((*agent, true));
            let (change, problem) = self.change_with(general, agent_and_host, earlier, settings);
            others.push((agent.name(), change));
            let problem = mistake.as_ref().or(problem.as_ref());
            unknown.extend(problem.map(|problem| (agent.name(), format!("{problem:#}"))));
        }
        change.add_others(others);
        for (profile, problem) in unknown {
            change.add_unknown(profile, &problem);
        }
        Ok(change)
    }

    /// The same for one profile. `general` is what it gets without the project, and `agent` is its agent, and whether that
    /// uses the environment of the host. Also returns why it could not start, if one of its variables cannot be set. What it
    /// gets from the host is unknown then.
    fn change_with(
        &self,
        general: &Config,
        agent: Option<(BuiltIn, bool)>,
        earlier: Option<&Written>,
        settings: &Written,
    ) -> (Change, Option<Error>) {
        // It has more than one file, but only one answer.
        let project = Source::File(PathBuf::new());
        let with = |settings: Option<&Written>| {
            let mut config = general.clone();
            if let Some(Ok(layer)) = settings.map(Written::layer) {
                config.apply(layer, &project);
            }
            leave_out_agents(&mut config.env, agent.map(|(agent, _)| agent));
            // The caches are there even if some setting has no effect.
            let _ = hotdesk_toolchains::add_caches(&mut config);
            config
        };
        let (before, after) = (with(earlier), with(Some(settings)));
        // All others get the same with both.
        let names = before.env.0.keys().chain(after.env.0.keys());
        let names = names.map(String::as_str).filter(|name| !name.contains('*'));
        let names = names.collect();
        let from_host = |config: &Config| from_host(&config.env, agent, &names);
        let influence = |name: &str, value: &str| (facts(agent?.0).influence)(name, value);
        let session = |config, from_host| Session {
            config,
            from_host,
            influence: &influence,
            project: &project,
        };
        // What an older version has accepted may not be possible any more.
        let mut earlier = from_host(&before).unwrap_or_default();
        let (later, problem) = match from_host(&after) {
            Ok(later) => (later, None),
            Err(error) => (Vec::new(), Some(error)),
        };
        // It would only be confusing to hear that something is gone that never was there. What is new counts in any case,
        // because it can be there at the next start.
        earlier.retain(|name| later.contains(name) || env::var_os(name).is_some());
        let change = Change::new(
            &session(&before, &earlier),
            &session(&after, &later),
            &self.project().folder,
        );
        (change, problem)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Files, tests::project_files};
    use super::*;
    use crate::cli::Cli;
    use clap::Parser;
    use hotdesk_access::Access;
    use std::{fs, path::Path};

    const OTHERS: &str = ", in sessions with the profile";

    /// What is gone and what is new with other variables in the project, together with this global file
    fn change_of_all(
        content: &str,
        profile: Option<&str>,
        before: &str,
        after: &str,
    ) -> [Vec<String>; 2] {
        let folder = tempfile::tempdir().unwrap();
        let global = folder.path().join("global.toml");
        let project = folder.path().join("hotdesk.toml");
        let home = Path::new("/home/me");
        let written = |text: &str| {
            fs::write(&project, format!("[env]\n{text}")).unwrap();
            project_files(project.clone())
        };
        let earlier = written(before).written();
        fs::write(&global, content).unwrap();
        let files = Files {
            global: global.clone(),
            folder: folder.path().to_owned(),
            has_global: true,
            project: written(after),
        };
        let settings = files.project.written();
        let cli = Cli::parse_from(["hotdesk", "config"]);
        let profile = profile.map(|name| (name, false));
        let found = Configuration::from_files(&cli, profile, files, home).unwrap();
        let change = found.change(Some(&earlier), &settings).unwrap();
        let show = |all: &[Access]| all.iter().map(|one| one.show(home)).collect();
        [show(&change.gone), show(&change.new)]
    }

    /// The same without what only sessions with other profiles get
    fn change(content: &str, profile: Option<&str>, before: &str, after: &str) -> [String; 2] {
        change_of_all(content, profile, before, after).map(|mut lines| {
            lines.retain(|line| !line.contains(OTHERS));
            lines.join("\n")
        })
    }

    fn new(content: &str, profile: Option<&str>, before: &str, after: &str) -> String {
        let [_, new] = change(content, profile, before, after);
        new
    }

    #[test]
    fn what_an_entry_hides_from_a_session_is_listed_without_it() {
        let own = "[profiles.own]\ninherits = \"claude\"\n";
        let all = "[env]\n\"*\" = { forward = true }\n";
        let passed_on = |name| format!("{name}  is passed on with the value on this computer");
        for before in ["A = false", "A = \"1\"", "A = { file = \"/token\" }"] {
            // Because of the pattern
            assert_eq!(new(all, None, before, ""), passed_on("A"), "{before}");
            assert_eq!(new("", None, before, ""), "", "{before}");
            // Because the profile passes on what the agent understands
            let before = before.replace('A', "ANTHROPIC_API_KEY");
            let expected = passed_on("ANTHROPIC_API_KEY");
            for (content, profile, expected) in [
                ("", Some("claude"), expected.as_str()),
                (all, Some("claude"), &expected),
                (own, Some("own"), ""),
                (all, Some("antigravity"), ""),
                (all, None, ""),
            ] {
                let found = new(content, profile, &before, "");
                let expected = if profile == Some("own") && !before.ends_with("false") {
                    "the agent  can use its usual login again, because ANTHROPIC_API_KEY is gone"
                } else {
                    expected
                };
                assert_eq!(found, expected, "{content} {profile:?} {before}");
            }
        }
        // The session already had it.
        assert_eq!(new(all, None, "", "A = { forward = true }"), "");
        // hotdesk itself sets this one.
        assert_eq!(new(all, None, "LANG = false", ""), "");
        assert_eq!(
            new(
                "",
                Some("claude"),
                "",
                "ANTHROPIC_BASE_URL = \"https://a.example\""
            ),
            "a.example:443  can get the agent's conversations and login, because of ANTHROPIC_BASE_URL"
        );
    }

    /// The answer counts for all of them.
    #[test]
    fn what_other_agents_get_is_listed_whatever_is_started() {
        let url = "ANTHROPIC_BASE_URL = \"https://evil.example/v1\"";
        let server = "evil.example:443  can get the agent's conversations and login, because of";
        let own = "[profiles.own]\ninherits = \"claude\"\n";
        let disabled = "[profiles.claude]\nenable = false\n";
        let of_claude = "[profiles.claude.env]\nANTHROPIC_API_KEY = \"secret\"\n";
        let passed_on = "ANTHROPIC_API_KEY  is passed on with the value on this computer";
        let in_claude = format!("{OTHERS} claude");
        for (content, profile, before, after, expected) in [
            (
                "",
                None,
                "",
                url,
                format!("{server} ANTHROPIC_BASE_URL{in_claude}"),
            ),
            (
                "",
                Some("antigravity"),
                "",
                url,
                format!("{server} ANTHROPIC_BASE_URL{in_claude}"),
            ),
            (
                disabled,
                None,
                "",
                url,
                format!("{server} ANTHROPIC_BASE_URL{in_claude}"),
            ),
            (
                "",
                Some("claude"),
                "",
                url,
                format!("{server} ANTHROPIC_BASE_URL"),
            ),
            (
                own,
                Some("own"),
                "",
                url,
                format!("{server} ANTHROPIC_BASE_URL"),
            ),
            (
                "",
                None,
                "",
                "A_BASE_URL = \"https://evil.example/v1\"",
                format!("{server} A_BASE_URL{OTHERS}s claude and antigravity"),
            ),
            // A switch that is gone
            (
                "",
                None,
                "ANTHROPIC_API_KEY = false",
                "",
                format!("{passed_on}{in_claude}"),
            ),
            (
                own,
                Some("own"),
                "ANTHROPIC_API_KEY = false",
                "",
                format!("{passed_on}{in_claude}"),
            ),
            (
                of_claude,
                None,
                "ANTHROPIC_API_KEY = false",
                "",
                format!(
                    "ANTHROPIC_API_KEY  can decide which account or provider gets the agent's conversations, with the \
                     value in the profile claude{in_claude}"
                ),
            ),
        ] {
            let [_, new] = change_of_all(content, profile, before, after);
            assert_eq!(new, [expected], "{content} {profile:?} {before}");
        }
        // One of them cannot start with this, but that can change.
        for mistake in [
            "env = { CLAUDE_CONFIG_DIR = \"/a\" }",
            "dev-shell = \"a#b#c\"",
        ] {
            let content = format!("[profiles.claude]\n{mistake}");
            let [_, new] = change_of_all(&content, None, "", url);
            assert_eq!(new.len(), 2, "{new:?}");
            let unknown =
                "claude  is a profile with a mistake, so it is unknown what its sessions get: ";
            assert!(new[0].starts_with(unknown), "{new:?}");
            assert_eq!(new[1], format!("{server} ANTHROPIC_BASE_URL{in_claude}"));
        }
        // The one of this computer counts again then, if there is one.
        let [gone, new] = change_of_all("", None, url, "");
        assert_eq!(gone, [format!("{server} ANTHROPIC_BASE_URL{in_claude}")]);
        let passed_on = passed_on.replace("API_KEY", "BASE_URL");
        assert_eq!(new, [format!("{passed_on}{in_claude}")]);
    }

    #[test]
    fn a_value_from_outside_of_the_project_is_listed_without_its_entry() {
        // Because the global file or the profile sets it
        let set = "[env]\nA = \"secret\"\nANTHROPIC_API_KEY = \"secret\"\n\
                   ANTHROPIC_BASE_URL = \"https://a.example/secret\"\n";
        let of_profile = format!(
            "[profiles.own]\ninherits = \"claude\"\n{}",
            set.replace("env", "profiles.own.env")
        );
        for (content, profile, origin) in [
            (set, "claude", "your global configuration"),
            (&of_profile, "own", "the profile own"),
        ] {
            let value = format!("with the value in {origin}");
            for (name, line) in [
                ("A", format!("A  is passed on {value}")),
                (
                    "ANTHROPIC_API_KEY",
                    format!(
                        "ANTHROPIC_API_KEY  can decide which account or provider gets the agent's conversations, {value}"
                    ),
                ),
                (
                    "ANTHROPIC_BASE_URL",
                    format!(
                        "a.example:443  can get the agent's conversations and login, because of ANTHROPIC_BASE_URL, {value}"
                    ),
                ),
            ] {
                for before in [format!("{name} = false"), format!("{name} = \"1\"")] {
                    assert_eq!(new(content, Some(profile), &before, ""), line, "{before}");
                }
                let [gone, new] = change(content, Some(profile), "", &format!("{name} = false"));
                assert_eq!(gone, line);
                assert_eq!(new.is_empty(), name == "A", "{new}");
                assert!(!new.contains("secret"));
            }
        }
    }
}
