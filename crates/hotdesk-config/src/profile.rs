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
    allowed_in: Option<Vec<String>>,
    ask_in: Option<Vec<String>>,
    version: Option<String>,
    package: Option<PathBuf>,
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
    allowed_in: Option<Vec<String>>,
    ask_in: Option<Vec<String>>,
    agent: Option<Agent>,
    layer: Layer,
}

/// Which version of the agent a session gets
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Agent {
    /// A version that hotdesk downloads, as the user has written it
    Version(String),
    /// A package in the host's Nix store, as the user has written it
    Package(PathBuf),
}

/// The project groups in which a profile starts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Limits {
    pub allowed_in: Vec<String>,
    /// Only after a question each time
    pub ask_in: Vec<String>,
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
    /// Nothing if it starts everywhere
    pub limits: Option<Limits>,
    /// Whether the user has defined it. Then only the configuration decides which account it uses, and not the
    /// environment of the host.
    pub is_own: bool,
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
            check_name("profile", &name)?;
            let (layer, inherits, enable, state, allowed_in, ask_in, version, package) =
                table.split(folder, home);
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
            let agent = match (version, package) {
                (Some(_), Some(_)) => {
                    bail!("the profile '{name}' has both version and package. Only one is possible")
                }
                (version, package) => version.map(Agent::Version).or(package.map(Agent::Package)),
            };
            let profile = Profile {
                inherits,
                is_disabled: enable == Some(false),
                state: state.map(|path| path.resolve(folder, home)),
                allowed_in,
                ask_in,
                agent,
                layer,
            };
            profiles.0.insert(name, profile);
        }
        for name in profiles.0.keys() {
            profiles.with_ancestors(name)?;
        }
        Ok(profiles)
    }

    /// Fails if a profile names a group that does not exist, or limits that make no sense.
    pub(crate) fn check_groups(&self, exists: impl Fn(&str) -> bool) -> Result<()> {
        for name in self.0.keys() {
            let Some(Limits { allowed_in, ask_in }) = limits(&self.with_ancestors(name)?) else {
                continue;
            };
            if let Some(group) = allowed_in
                .iter()
                .chain(&ask_in)
                .find(|group| !exists(group))
            {
                bail!(
                    "the profile '{name}' names the project group '{group}', which does not exist"
                );
            }
            if let Some(group) = allowed_in.iter().find(|group| ask_in.contains(group)) {
                bail!(
                    "the profile '{name}' has the project group '{group}' in allowed-in and in ask-in"
                );
            }
            ensure!(
                !allowed_in.is_empty() || !ask_in.is_empty(),
                "the profile '{name}' starts nowhere, because its allowed-in or ask-in is empty. To switch it off, \
                 use enable = false"
            );
        }
        Ok(())
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.0.keys().map(String::as_str)
    }

    /// Those that can be started.
    pub fn enabled(&self) -> impl Iterator<Item = &str> {
        let enabled = self.0.iter().filter(|(_, profile)| !profile.is_disabled);
        enabled.map(|(name, _)| name.as_str())
    }

    /// The folders with the agent's state that VMs of any profile can write to, and whether the user has defined that
    /// profile. Nothing stands for the usual folder. If only profiles that are disabled use that one, it is not here:
    /// no VM gets it, and it belongs to the agent of the host. A folder that a disabled one names is, because the
    /// user may have switched it off after it was used.
    pub fn states(&self) -> impl Iterator<Item = (Option<PathBuf>, bool)> {
        let states = self.0.iter().map(|(name, profile)| {
            let state = self.with_ancestors(name).unwrap_or_default();
            let state = state.iter().find_map(|(_, profile)| profile.state.clone());
            (profile.is_disabled, state, name != BUILT_IN)
        });
        states
            .filter(|(is_disabled, state, _)| !is_disabled || state.is_some())
            .map(|(_, state, is_own)| (state, is_own))
    }

    /// What the user has chosen for this profile, with the name of the profile that says so. Without a name, it is the one
    /// that is built in, also if that is disabled.
    pub fn agent(&self, name: Option<&str>) -> Option<(&Agent, &str)> {
        let profiles = self.with_ancestors(name.unwrap_or(BUILT_IN)).ok()?;
        let mut profiles = profiles.into_iter();
        profiles.find_map(|(name, profile)| Some((profile.agent.as_ref()?, name)))
    }

    /// What each profile itself says about this, also if it is disabled, with its name
    pub fn agents(&self) -> impl Iterator<Item = (&Agent, &str)> {
        let profiles = self.0.iter();
        profiles.filter_map(|(name, profile)| Some((profile.agent.as_ref()?, name.as_str())))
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
                let limits = limits(&profiles);
                let layers = profiles.into_iter().rev();
                return Ok(Chosen {
                    is_own: name != BUILT_IN,
                    limits,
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

/// What the profiles say, the most specific first. Each of the two settings is inherited by itself.
fn limits(profiles: &[(&str, &Profile)]) -> Option<Limits> {
    let find = |setting: fn(&Profile) -> &Option<Vec<String>>| {
        profiles
            .iter()
            .find_map(|(_, profile)| setting(profile).clone())
    };
    let allowed_in = find(|profile| &profile.allowed_in);
    let ask_in = find(|profile| &profile.ask_in);
    if allowed_in.is_none() && ask_in.is_none() {
        return None;
    }
    Some(Limits {
        allowed_in: allowed_in.unwrap_or_default(),
        ask_in: ask_in.unwrap_or_default(),
    })
}

/// Whether this can be the name of a profile or a group, or the key of a cache. It is a word on the command line, and must not look like
/// an option.
pub fn is_name(name: &str) -> bool {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    !name.is_empty() && !name.starts_with('-') && name.chars().all(is_plain)
}

pub(crate) fn check_name(what: &str, name: &str) -> Result<()> {
    ensure!(
        is_name(name),
        "the {what} '{name}' has an unusual name. Only letters, digits, hyphens and underscores are possible"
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
            assert_eq!(profiles.states().collect::<Vec<_>>(), [(None, false)]);
            let chosen = profiles.choose("claude").unwrap();
            assert_eq!(chosen.state, None);
            assert!(!chosen.is_own);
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
        assert!(chosen.is_own);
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
    fn a_state_counts_if_a_vm_may_have_it() {
        let states = |content: &str| profiles(content).unwrap().states().collect::<Vec<_>>();
        let named = |path: &str, is_own| (Some(PathBuf::from(path)), is_own);
        let work = "[work]\ninherits = \"claude\"\nstate = \"/work\"";
        assert_eq!(states(work), [(None, false), named("/work", true)]);
        assert_eq!(
            states(&format!("[claude]\nenable = false\n{work}\nenable = false")),
            [named("/work", true)]
        );
        assert_eq!(
            states("[claude]\nenable = false\n[own]\ninherits = \"claude\""),
            [(None, true)]
        );
        assert_eq!(
            states("[claude]\nstate = \"/a\"\n[own]\ninherits = \"claude\""),
            [named("/a", false), named("/a", true)]
        );
    }

    #[test]
    fn the_agent_is_inherited() {
        let profiles = profiles(
            r#"
            [claude]
            enable = false
            package = "/a"
            [child]
            inherits = "claude"
            [own]
            inherits = "child"
            version = "1"
            "#,
        )
        .unwrap();
        let (a, b) = (Agent::Package("/a".into()), Agent::Version("1".into()));
        assert_eq!(profiles.agent(None), Some((&a, "claude")));
        assert_eq!(profiles.agent(Some("child")), Some((&a, "claude")));
        assert_eq!(profiles.agent(Some("own")), Some((&b, "own")));
        assert_eq!(Profiles::default().agent(None), None);
    }

    #[test]
    fn the_agent_comes_from_one_place() {
        let both = "[claude]\nversion = \"1\"\npackage = \"/a\"";
        let error = profiles(both).unwrap_err().to_string();
        assert!(error.contains("both version and package"), "{error}");
    }

    #[test]
    fn limits_are_inherited_and_make_sense() {
        let base = "[base]\ninherits = \"claude\"\nallowed-in = [\"a\"]\n\
                    [child]\ninherits = \"base\"\n";
        let limits = |more: &str| {
            let profiles = profiles(&format!("{base}{more}"))?;
            profiles.check_groups(|group| ["a", "b"].contains(&group))?;
            Ok::<_, anyhow::Error>(profiles.choose("child")?.limits)
        };
        let expected = |allowed_in: &[&str], ask_in: &[&str]| {
            let own = |groups: &[&str]| groups.iter().map(ToString::to_string).collect();
            Some(Limits {
                allowed_in: own(allowed_in),
                ask_in: own(ask_in),
            })
        };
        assert_eq!(limits("").unwrap(), expected(&["a"], &[]));
        assert_eq!(
            limits("ask-in = [\"b\"]").unwrap(),
            expected(&["a"], &["b"])
        );
        assert_eq!(
            limits("allowed-in = [\"b\"]").unwrap(),
            expected(&["b"], &[])
        );
        assert_eq!(profiles("").unwrap().choose("claude").unwrap().limits, None);
        for (more, message) in [
            ("ask-in = [\"c\"]", "'c', which does not exist"),
            ("ask-in = [\"a\"]", "'a' in allowed-in and in ask-in"),
            ("allowed-in = []", "starts nowhere"),
        ] {
            let error = limits(more).unwrap_err().to_string();
            assert!(error.contains(message), "{more}: {error}");
        }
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
