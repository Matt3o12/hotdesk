//! Profiles: variants of an agent, each with settings of its own.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

use crate::{
    BuiltIn, Layer,
    instructions::{Instructions, InstructionsText},
    layer::table,
    state::{StateChoice, StateText},
};

table!(Table {
    inherits: Option<String>,
    enable: Option<bool>,
    state: Option<StateText>,
    global_instructions: Option<InstructionsText>,
    allowed_in: Option<Vec<String>>,
    ask_in: Option<Vec<String>>,
    version: Option<String>,
    package: Option<PathBuf>,
});

/// A profile as it is in the file
#[derive(Deserialize)]
#[serde(transparent)]
pub struct ProfileTable(Table);

#[derive(Debug, Default, PartialEq)]
struct Profile {
    /// Nothing for those that are built in
    inherits: Option<String>,
    is_disabled: bool,
    state: Option<StateChoice>,
    instructions: Option<Instructions>,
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

/// Without a choice of the user. Every agent has this version.
impl Default for Agent {
    fn default() -> Self {
        Self::Version("latest".to_owned())
    }
}

/// The project groups in which a profile starts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Limits {
    pub allowed_in: Vec<String>,
    /// Only after a question each time
    pub ask_in: Vec<String>,
}

/// A folder of the user with the state of an agent that VMs can write to
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub built_in: BuiltIn,
    /// Nothing stands for the usual folder.
    pub folder: Option<PathBuf>,
    /// Whether the user has defined the profile that uses it
    pub is_own: bool,
}

/// All profiles, also those that are disabled.
#[derive(Debug)]
pub struct Profiles(BTreeMap<String, Profile>);

/// A profile together with those that it inherits from.
#[derive(Debug, PartialEq, Eq)]
pub struct Chosen {
    /// The agent that it starts
    pub built_in: BuiltIn,
    /// From general to specific, each with the name of its profile
    pub layers: Vec<(String, Layer)>,
    /// Where the agent's state is, if it is not in the usual folder
    pub state: Option<StateChoice>,
    /// The global instructions for the VM, if they are not those of the host
    pub instructions: Option<Instructions>,
    /// Nothing if it starts everywhere
    pub limits: Option<Limits>,
    /// Whether the user has defined it. Then only the configuration decides which account it uses, and not the
    /// environment of the host.
    pub is_own: bool,
}

impl Default for Profiles {
    fn default() -> Self {
        let built_in = BuiltIn::ALL.map(|agent| (agent.name().to_owned(), Profile::default()));
        Self(built_in.into())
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
            let (
                layer,
                inherits,
                enable,
                state,
                instructions,
                allowed_in,
                ask_in,
                version,
                package,
            ) = table.split(folder, home);
            if BuiltIn::from_name(&name).is_some() {
                ensure!(
                    inherits.is_none(),
                    "the profile '{name}' is built in and cannot inherit from another"
                );
            } else {
                ensure!(
                    inherits.is_some(),
                    "the profile '{name}' does not say what it starts. Add {}",
                    BuiltIn::ALL
                        .map(|agent| format!("inherits = \"{}\"", agent.name()))
                        .join(" or ")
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
                state: state.map(|state| state.resolve(folder, home)),
                instructions: instructions.map(|file| file.resolve(folder, home)),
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

    /// Whether the user has set something for this profile.
    pub fn is_configured(&self, name: &str) -> bool {
        let profile = self.0.get(name);
        profile.is_some_and(|profile| *profile != Profile::default())
    }

    /// Those that can be started.
    pub fn enabled(&self) -> impl Iterator<Item = &str> {
        let enabled = self.0.iter().filter(|(_, profile)| !profile.is_disabled);
        enabled.map(|(name, _)| name.as_str())
    }

    /// The folders with the agents' state that VMs of any profile can write to. If only disabled profiles use the usual
    /// folder of an agent, it is not here: no VM gets it, and it belongs to the agent of the host. A folder that a
    /// disabled one names is, because the user may have switched it off after it was used. States that only VMs use are
    /// not here, because hotdesk keeps them.
    pub fn states(&self) -> impl Iterator<Item = State> {
        let states = self.0.iter().filter_map(|(name, profile)| {
            let state = state(&self.with_ancestors(name).unwrap_or_default());
            let folder = match state {
                Some(StateChoice::Folder(folder)) => Some(folder),
                Some(_) => return None,
                None => None,
            };
            let state = State {
                built_in: self.built_in(Some(name)),
                folder,
                is_own: BuiltIn::from_name(name).is_none(),
            };
            Some((profile.is_disabled, state))
        });
        states
            .filter(|(is_disabled, state)| !is_disabled || state.folder.is_some())
            .map(|(_, state)| state)
    }

    /// The agent that a profile starts. Without a name, or for one that does not exist, it is the default one.
    pub fn built_in(&self, name: Option<&str>) -> BuiltIn {
        let profiles = name.and_then(|name| self.with_ancestors(name).ok());
        built_in(&profiles.unwrap_or_default())
    }

    /// What a session with this profile installs, with the name of the profile that chooses it, if one does. Without a
    /// name, it is the default agent as its built-in profile has it, but only if a profile that can be started runs it.
    pub fn agent(&self, name: Option<&str>) -> Option<(Agent, Option<&str>)> {
        let default = BuiltIn::default();
        let is_needed = |name| self.built_in(Some(name)) == default;
        if name.is_none() && !self.enabled().any(is_needed) {
            return None;
        }
        let profiles = self.with_ancestors(name.unwrap_or(default.name())).ok()?;
        let mut profiles = profiles.into_iter();
        let chosen =
            profiles.find_map(|(name, profile)| Some((profile.agent.clone()?, Some(name))));
        Some(chosen.unwrap_or_default())
    }

    /// What each profile itself says about this, also if it is disabled, with the agent that it starts and its name
    pub fn agents(&self) -> impl Iterator<Item = (BuiltIn, &Agent, &str)> {
        let profiles = self.0.iter();
        profiles.filter_map(|(name, profile)| {
            let agent = profile.agent.as_ref()?;
            Some((self.built_in(Some(name)), agent, name.as_str()))
        })
    }

    /// Fails if there is no such profile, or if it is disabled.
    pub fn choose(&self, name: &str) -> Result<Chosen> {
        let problem = match self.0.get(name) {
            None => format!("there is no profile named '{name}'"),
            Some(profile) if profile.is_disabled => format!("the profile '{name}' is disabled"),
            Some(_) => {
                let profiles = self.with_ancestors(name)?;
                let state = state(&profiles);
                let mut all = profiles.iter();
                let instructions = all.find_map(|(_, profile)| profile.instructions.clone());
                let limits = limits(&profiles);
                let built_in = built_in(&profiles);
                let layers = profiles.into_iter().rev();
                return Ok(Chosen {
                    built_in,
                    is_own: BuiltIn::from_name(name).is_none(),
                    limits,
                    layers: layers
                        .map(|(name, profile)| (name.to_owned(), profile.layer.clone()))
                        .collect(),
                    state,
                    instructions,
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

/// The agent to which a profile goes back. Its ancestors come after it.
fn built_in(profiles: &[(&str, &Profile)]) -> BuiltIn {
    let last = profiles.last();
    last.and_then(|(name, _)| BuiltIn::from_name(name))
        .unwrap_or_default()
}

/// What the most specific profile says that says something
fn state(profiles: &[(&str, &Profile)]) -> Option<StateChoice> {
    let mut profiles = profiles.iter();
    profiles.find_map(|(_, profile)| profile.state.clone())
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

    fn usual(built_in: BuiltIn) -> State {
        State {
            built_in,
            folder: None,
            is_own: false,
        }
    }

    #[test]
    fn instructions_are_inherited() {
        let text = "[claude]\nglobal-instructions = \"a.md\"\n[same]\ninherits = \"claude\"\n\
                    [none]\ninherits = \"same\"\nglobal-instructions = false";
        let tables = toml::from_str(text).unwrap();
        let profiles = Profiles::new(tables, Path::new("/config"), Path::new("/")).unwrap();
        let file = Some(Instructions::File("/config/a.md".into()));
        for (name, expected) in [
            ("claude", file.clone()),
            ("same", file),
            ("none", Some(Instructions::Nothing)),
            ("antigravity", None),
        ] {
            assert_eq!(profiles.choose(name).unwrap().instructions, expected);
        }
    }

    #[test]
    fn both_agents_are_always_there() {
        for profiles in [Profiles::default(), profiles("").unwrap()] {
            let names: Vec<_> = profiles.enabled().collect();
            assert_eq!(names, ["antigravity", "claude"]);
            let states: Vec<_> = profiles.states().collect();
            assert_eq!(states, [BuiltIn::Antigravity, BuiltIn::Claude].map(usual));
            for built_in in BuiltIn::ALL {
                let chosen = profiles.choose(built_in.name()).unwrap();
                assert_eq!(chosen.built_in, built_in);
                assert_eq!(chosen.state, None);
                assert!(!chosen.is_own);
                let layers = [(built_in.name().to_owned(), Layer::default())];
                assert_eq!(chosen.layers, layers);
            }
            assert_eq!(profiles.built_in(None), BuiltIn::Claude);
        }
    }

    #[test]
    fn a_profile_starts_the_agent_that_it_goes_back_to() {
        let profiles = profiles(
            r#"
            [antigravity]
            state = "/a"
            package = "/p"
            [child]
            inherits = "antigravity"
            [grandchild]
            inherits = "child"
            [work]
            inherits = "claude"
            version = "stable"
            "#,
        )
        .unwrap();
        for (name, expected) in [
            ("grandchild", BuiltIn::Antigravity),
            ("work", BuiltIn::Claude),
        ] {
            let chosen = profiles.choose(name).unwrap();
            assert_eq!(chosen.built_in, expected);
            assert!(chosen.is_own);
        }
        let agents: Vec<_> = profiles
            .agents()
            .map(|(agent, _, name)| (agent, name))
            .collect();
        assert_eq!(
            agents,
            [
                (BuiltIn::Antigravity, "antigravity"),
                (BuiltIn::Claude, "work")
            ]
        );
        // What one agent says never counts for the other one.
        assert_eq!(profiles.agent(None), Some((Agent::default(), None)));
        assert_eq!(profiles.choose("work").unwrap().state, None);
        let (_, name) = profiles.agent(Some("grandchild")).unwrap();
        assert_eq!(name, Some("antigravity"));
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
            ["antigravity", "other", "work", "work-large"]
        );
        let chosen = profiles.choose("work-large").unwrap();
        assert!(chosen.is_own);
        let folder = |path: &str| Some(StateChoice::Folder(path.into()));
        assert_eq!(chosen.state, folder("/config/work"));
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
        assert_eq!(state, folder("/home/me/state"));
    }

    #[test]
    fn a_state_counts_if_a_vm_may_have_it() {
        let states = |content: &str| {
            let content = format!("[antigravity]\nenable = false\n{content}");
            let profiles = profiles(&content).unwrap();
            profiles.states().collect::<Vec<_>>()
        };
        let of = |folder: Option<&str>, is_own| State {
            folder: folder.map(PathBuf::from),
            is_own,
            ..usual(BuiltIn::Claude)
        };
        let named = |path, is_own| of(Some(path), is_own);
        let work = "[work]\ninherits = \"claude\"\nstate = \"/work\"";
        assert_eq!(states(work), [of(None, false), named("/work", true)]);
        let own = "[claude]\nstate = \":repo\"\n[a]\ninherits = \"claude\"\n[b]\ninherits = \"a\"\nstate = \"/b\"";
        assert_eq!(states(own), [named("/b", true)]);
        assert_eq!(
            states(&format!("[claude]\nenable = false\n{work}\nenable = false")),
            [named("/work", true)]
        );
        assert_eq!(
            states("[claude]\nenable = false\n[own]\ninherits = \"claude\""),
            [of(None, true)]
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
        assert_eq!(profiles.agent(None), Some((a.clone(), Some("claude"))));
        assert_eq!(profiles.agent(Some("child")), Some((a, Some("claude"))));
        assert_eq!(profiles.agent(Some("own")), Some((b, Some("own"))));
        let newest = Some((Agent::default(), None));
        assert_eq!(Profiles::default().agent(None), newest);
    }

    #[test]
    fn a_shell_only_has_the_default_agent_if_a_profile_runs_it() {
        let off = "[claude]\nenable = false\nversion = \"stable\"\n";
        let other = "[other]\ninherits = \"antigravity\"\n";
        let child = "[child]\ninherits = \"claude\"\n[work]\ninherits = \"child\"\n";
        let stable = Agent::Version("stable".to_owned());
        for (content, expected) in [
            (format!("{off}{other}"), None),
            (format!("{off}{child}enable = false"), Some(stable)),
            (
                "[antigravity]\nenable = false".to_owned(),
                Some(Agent::default()),
            ),
        ] {
            let profiles = profiles(&content).unwrap();
            let agent = profiles.agent(None).map(|(agent, _)| agent);
            assert_eq!(agent, expected, "{content}");
        }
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
            "there is no profile named 'claud'. Available are: antigravity, claude"
        );
        let none = "[antigravity]\nenable = false\n[claude]\nenable = false\n";
        let work = &format!("{none}[work]\ninherits = \"claude\"");
        assert_eq!(
            error(work, "claude"),
            "the profile 'claude' is disabled. Available are: work"
        );
        assert_eq!(
            error(none, "claude"),
            "the profile 'claude' is disabled, and all others are disabled"
        );
    }

    #[test]
    fn mistakes_are_found_in_every_profile() {
        for (content, message) in [
            (
                "[work]",
                "Add inherits = \"claude\" or inherits = \"antigravity\"",
            ),
            ("[claude]\ninherits = \"a\"", "built in"),
            ("[antigravity]\ninherits = \"claude\"", "built in"),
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
