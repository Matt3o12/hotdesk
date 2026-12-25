//! Profiles: variants of an agent, each with settings of its own.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

use crate::{Layer, host_path::HostPath, layer::table};

/// The profile that hotdesk brings. All others go back to it.
const BUILT_IN: &str = "claude";

table!(Table {
    inherits: Option<String>,
    enable: Option<bool>,
    state: Option<HostPath>,
});

/// A profile as it is in the file
#[derive(Deserialize)]
#[serde(transparent)]
pub struct ProfileTable(Table);

#[derive(Debug, Default)]
struct Profile {
    /// Nothing for the one that is built in
    inherits: Option<String>,
    is_disabled: bool,
    state: Option<PathBuf>,
    layer: Layer,
}

/// All profiles, also those that are disabled.
#[derive(Debug)]
pub struct Profiles(BTreeMap<String, Profile>);

/// A profile together with those that it inherits from.
#[derive(Debug, PartialEq, Eq)]
pub struct Chosen {
    /// From general to specific, each with the name of its profile
    pub layers: Vec<(String, Layer)>,
    /// The folder with the agent's state, if it is not the usual one
    pub state: Option<PathBuf>,
}

impl Default for Profiles {
    fn default() -> Self {
        Self(BTreeMap::from([(BUILT_IN.to_owned(), Profile::default())]))
    }
}

impl Profiles {
    /// Finds mistakes in all of them, so that a profile does not only fail once somebody needs it.
    pub(crate) fn new(
        tables: BTreeMap<String, ProfileTable>,
        folder: &Path,
        home: &Path,
    ) -> Result<Self> {
        let mut profiles = Self::default();
        for (name, ProfileTable(table)) in tables {
            check_name(&name)?;
            let (layer, inherits, enable, state) = table.split(folder, home);
            if name == BUILT_IN {
                ensure!(
                    inherits.is_none(),
                    "the profile '{name}' is built in and cannot inherit from another"
                );
            } else {
                ensure!(
                    inherits.is_some(),
                    "the profile '{name}' does not say what it starts. Add inherits = \"{BUILT_IN}\""
                );
            }
            let profile = Profile {
                inherits,
                is_disabled: enable == Some(false),
                state: state.map(|path| path.resolve(folder, home)),
                layer,
            };
            profiles.0.insert(name, profile);
        }
        for name in profiles.0.keys() {
            profiles.with_ancestors(name)?;
        }
        Ok(profiles)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// Those that can be started.
    pub fn enabled(&self) -> impl Iterator<Item = &str> {
        let enabled = self.0.iter().filter(|(_, profile)| !profile.is_disabled);
        enabled.map(|(name, _)| name.as_str())
    }

    /// Fails if there is no such profile, or if it is disabled.
    pub fn choose(&self, name: &str) -> Result<Chosen> {
        let problem = match self.0.get(name) {
            None => format!("there is no profile named '{name}'"),
            Some(profile) if profile.is_disabled => format!("the profile '{name}' is disabled"),
            Some(_) => {
                let profiles = self.with_ancestors(name)?;
                let state = profiles
                    .iter()
                    .find_map(|(_, profile)| profile.state.clone());
                let layers = profiles.into_iter().rev();
                return Ok(Chosen {
                    layers: layers
                        .map(|(name, profile)| (name.to_owned(), profile.layer.clone()))
                        .collect(),
                    state,
                });
            }
        };
        let enabled: Vec<_> = self.enabled().collect();
        if enabled.is_empty() {
            bail!("{problem}, and all others are disabled");
        }
        bail!("{problem}. Available are: {}", enabled.join(", "));
    }

    /// The profile itself first
    fn with_ancestors(&self, name: &str) -> Result<Vec<(&str, &Profile)>> {
        let mut found = Vec::<(&str, &Profile)>::new();
        let mut next = Some(name);
        while let Some(name) = next {
            ensure!(
                !found.iter().any(|(other, _)| *other == name),
                "the profile '{name}' inherits from itself"
            );
            let (name, profile) = self.0.get_key_value(name).with_context(|| {
                let child = found.last().map_or(name, |(child, _)| child);
                format!("the profile '{child}' inherits from '{name}', which does not exist")
            })?;
            found.push((name, profile));
            next = profile.inherits.as_deref();
        }
        Ok(found)
    }
}

/// The name is a word on the command line, and must not look like an option.
fn check_name(name: &str) -> Result<()> {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    ensure!(
        !name.is_empty() && !name.starts_with('-') && name.chars().all(is_plain),
        "the profile '{name}' has an unusual name. Only letters, digits, hyphens and underscores are possible"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profiles(content: &str) -> Result<Profiles> {
        let tables = toml::from_str(content)?;
        Profiles::new(tables, Path::new("/config"), Path::new("/home/me"))
    }

    #[test]
    fn claude_is_always_there() {
        for profiles in [Profiles::default(), profiles("").unwrap()] {
            assert_eq!(profiles.enabled().collect::<Vec<_>>(), ["claude"]);
            let chosen = profiles.choose("claude").unwrap();
            assert_eq!(chosen.state, None);
            assert_eq!(chosen.layers, [("claude".to_owned(), Layer::default())]);
        }
    }

    #[test]
    fn a_profile_inherits_what_it_does_not_say() {
        let profiles = profiles(
            r#"
            [claude]
            enable = false
            memory = "4G"
            state = "~/state"
            [work]
            inherits = "claude"
            state = "work"
            [work.env]
            A = { file = "token" }
            [work-large]
            inherits = "work"
            memory = "8G"
            [other]
            inherits = "claude"
            "#,
        )
        .unwrap();
        assert_eq!(
            profiles.enabled().collect::<Vec<_>>(),
            ["other", "work", "work-large"]
        );
        let chosen = profiles.choose("work-large").unwrap();
        assert_eq!(chosen.state.as_deref(), Some(Path::new("/config/work")));
        let layers: Vec<_> = chosen
            .layers
            .iter()
            .map(|(name, layer)| (name.as_str(), layer.memory.map(|memory| memory.to_string())))
            .collect();
        assert_eq!(
            layers,
            [
                ("claude", Some("4G".to_owned())),
                ("work", None),
                ("work-large", Some("8G".to_owned())),
            ]
        );
        let (_, work) = chosen.layers.get(1).unwrap();
        let mut expected = Layer::parse("[env]\nA = { file = \"/config/token\" }").unwrap();
        expected.resolve(Path::new("/"), Path::new("/"));
        assert_eq!(*work, expected);
        let state = profiles.choose("other").unwrap().state;
        assert_eq!(state.as_deref(), Some(Path::new("/home/me/state")));
    }

    #[test]
    fn only_enabled_profiles_can_be_chosen() {
        let error = |content: &str, name: &str| {
            let error = profiles(content).unwrap().choose(name).unwrap_err();
            error.to_string()
        };
        assert_eq!(
            error("", "claud"),
            "there is no profile named 'claud'. Available are: claude"
        );
        let work = "[claude]\nenable = false\n[work]\ninherits = \"claude\"";
        assert_eq!(
            error(work, "claude"),
            "the profile 'claude' is disabled. Available are: work"
        );
        assert_eq!(
            error("[claude]\nenable = false", "claude"),
            "the profile 'claude' is disabled, and all others are disabled"
        );
    }

    #[test]
    fn mistakes_are_found_in_every_profile() {
        for (content, message) in [
            ("[work]", "Add inherits = \"claude\""),
            ("[claude]\ninherits = \"a\"", "built in"),
            (
                "[a]\ninherits = \"b\"",
                "'a' inherits from 'b', which does not exist",
            ),
            ("[a]\ninherits = \"a\"", "'a' inherits from itself"),
            (
                "[a]\ninherits = \"b\"\n[b]\ninherits = \"a\"",
                "inherits from itself",
            ),
            ("[-a]\ninherits = \"claude\"", "unusual name"),
            ("[\"a b\"]\ninherits = \"claude\"", "unusual name"),
            ("[\"\"]\ninherits = \"claude\"", "unusual name"),
            ("[a]\nstate = \"\"", "the path is empty"),
            ("[a]\nstat = \"/a\"", "unknown field `stat`"),
            ("[a.env]\nA = 1", "line 2"),
            ("[a.profiles.b]", "unknown field `profiles`"),
        ] {
            let error = format!("{:#}", profiles(content).unwrap_err());
            assert!(error.contains(message), "{content}: {error}");
        }
    }
}
