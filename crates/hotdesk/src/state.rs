//! The folders in which the agents keep their state, and which variables belong to which agent.
//!
//! This is the place that knows all agents. Each one has a crate of its own for everything else.

use std::{
    ffi::OsString,
    mem,
    path::{Path, PathBuf},
};

use anyhow::{Context, Error, Result};
use hotdesk_agent_account::{Account, Address};
use hotdesk_config::{BuiltIn, Profiles, State as Named};
use hotdesk_folders::Folders;
use hotdesk_notice::notice;
use hotdesk_rules::Rule;
use hotdesk_variables::Claims;

use crate::{configuration::Configuration, settings::Settings};

/// The core does not know which variables belong to a tool.
pub const CLAIMS: Claims = Claims {
    reserved: &[
        hotdesk_git::RESERVED,
        hotdesk_claude::RESERVED,
        hotdesk_antigravity::RESERVED,
    ],
    decided: &[hotdesk_claude::DECIDED, hotdesk_antigravity::DECIDED],
};

/// Whether a variable only means something to this agent, and may contain a login. Also for a pattern that only matches
/// such variables
pub fn decides(agent: BuiltIn, name: &str) -> bool {
    match agent {
        BuiltIn::Claude => hotdesk_claude::decides(name),
        BuiltIn::Antigravity => hotdesk_antigravity::decides(name),
    }
}

/// Whether a pattern with a `*` at the end matches variables that only mean something to this agent.
pub fn overlaps(agent: BuiltIn, pattern: &str) -> bool {
    match agent {
        BuiltIn::Claude => hotdesk_claude::overlaps(pattern),
        BuiltIn::Antigravity => hotdesk_antigravity::overlaps(pattern),
    }
}

/// Whose state it is, for messages
pub fn owner(agent: BuiltIn) -> &'static str {
    match agent {
        BuiltIn::Claude => "Claude's",
        BuiltIn::Antigravity => "Antigravity's",
    }
}

/// The places in the VM that the agent always needs. `is_usual` only matters for Claude, see [`hotdesk_claude::places`].
pub fn places(agent: BuiltIn, is_usual: bool) -> Vec<Rule> {
    match agent {
        BuiltIn::Claude => hotdesk_claude::places(is_usual),
        BuiltIn::Antigravity => hotdesk_antigravity::places(),
    }
}

/// Where an agent keeps its state
pub enum Located {
    Claude(hotdesk_claude::State),
    Antigravity(hotdesk_antigravity::State),
}

impl Located {
    /// `uses_host` is whether the environment of the host decides about what the configuration does not name.
    pub fn new(agent: BuiltIn, home: &Path, named: Option<&Path>, uses_host: bool) -> Result<Self> {
        Ok(match agent {
            BuiltIn::Claude => Self::Claude(hotdesk_claude::State::locate(home, named, uses_host)?),
            BuiltIn::Antigravity => {
                Self::Antigravity(hotdesk_antigravity::State::locate(home, named)?)
            }
        })
    }

    pub fn agent(&self) -> BuiltIn {
        match self {
            Self::Claude(_) => BuiltIn::Claude,
            Self::Antigravity(_) => BuiltIn::Antigravity,
        }
    }

    pub fn folder(&self) -> &Path {
        match self {
            Self::Claude(state) => &state.folder,
            Self::Antigravity(state) => &state.folder,
        }
    }
}

/// The agent's state folder for a session, and the same without links
pub struct AgentState {
    pub located: Located,
    pub folder: PathBuf,
    /// What the user may not expect
    pub warning: Option<String>,
    /// Whether the agent also gets its variables from the environment of the host
    pub uses_host: bool,
}

impl AgentState {
    /// Nothing without a profile.
    pub fn find(
        configuration: &Configuration,
        settings: &Settings,
        folders: &Folders,
    ) -> Result<Option<Self>> {
        if configuration.profile.is_none() {
            return Ok(None);
        }
        let agent = configuration.built_in;
        let (named, uses_host) = (
            configuration.state.as_deref(),
            !configuration.is_own_profile,
        );
        let owner = owner(agent);
        let located = Located::new(agent, &settings.home, named, uses_host)?;
        let folder = folders
            .state(located.folder())
            .with_context(|| format!("cannot use the folder with {owner} state"))?;
        let warning = (folder != located.folder()).then(|| {
            format!(
                "{owner} state in {} is {} in reality",
                located.folder().display(),
                folder.display()
            )
        });
        Ok(Some(Self {
            located,
            folder,
            warning,
            uses_host,
        }))
    }

    /// Creates the folder, and what the VM needs in it, if something is missing. Has to run before every session.
    pub fn create(&self) -> Result<()> {
        let agent = self.located.agent();
        let is_new = match agent {
            BuiltIn::Claude => hotdesk_claude::create(&self.folder)?,
            BuiltIn::Antigravity => hotdesk_antigravity::create(&self.folder)?,
        };
        if is_new {
            let folder = self.folder.display();
            notice(format!("created {folder} for {} state", owner(agent)));
        }
        Ok(())
    }
}

/// What the agent gets and what is known about it
#[derive(Default)]
pub struct Section {
    pub rules: Vec<Rule>,
    pub warnings: Vec<String>,
    /// Only certain if all programs of the VM are known
    pub uncertain_warnings: Vec<String>,
    /// A script that asks the agent at the end whether the user trusts the project
    pub trust_question: Option<OsString>,
    pub login: Login,
}

/// What is known about the login of the agent
#[derive(Default)]
pub enum Login {
    /// There is no agent.
    #[default]
    None,
    Claude(Box<hotdesk_claude::Section>),
    Antigravity(hotdesk_antigravity::Section),
}

impl Login {
    /// `variables` are all of the session. Nothing if this is not known.
    pub fn account(&self, variables: &[(String, OsString)]) -> Option<Account> {
        match self {
            Self::None => None,
            Self::Claude(section) => section.account(variables),
            Self::Antigravity(section) => section.account(variables),
        }
    }

    /// Fails if it is certain that the agent would end at once without another login.
    pub fn check(&self) -> Result<()> {
        match self {
            Self::None | Self::Claude(_) => Ok(()),
            Self::Antigravity(section) => section.check_login(),
        }
    }
}

impl From<hotdesk_claude::Section> for Section {
    fn from(mut section: hotdesk_claude::Section) -> Self {
        Self {
            rules: mem::take(&mut section.rules),
            warnings: mem::take(&mut section.warnings),
            uncertain_warnings: mem::take(&mut section.uncertain_warnings),
            trust_question: section.trust_question.take(),
            login: Login::Claude(section.into()),
        }
    }
}

impl From<hotdesk_antigravity::Section> for Section {
    fn from(mut section: hotdesk_antigravity::Section) -> Self {
        Self {
            rules: mem::take(&mut section.rules),
            warnings: mem::take(&mut section.warnings),
            login: Login::Antigravity(section),
            ..Self::default()
        }
    }
}

/// Whether the user has done anything with this profile. Everybody has one for each agent.
pub fn is_used(profiles: &Profiles, name: &str, home: &Path) -> bool {
    BuiltIn::from_name(name).is_none_or(|agent| was_used(agent, home))
        || profiles.is_configured(name)
}

/// Whether the user has used the agent on this computer, with its usual folder
fn was_used(agent: BuiltIn, home: &Path) -> bool {
    Located::new(agent, home, None, true).is_ok_and(|located| match located {
        Located::Claude(state) => state.folder.exists(),
        Located::Antigravity(state) => hotdesk_antigravity::was_used(&state.folder),
    })
}

/// What to say about a missing login if the session has a dev shell. Nobody knows its variables before it runs.
pub fn unless_dev_shell(error: &Error) -> String {
    format!("the agent only starts if the dev shell sets what is missing: {error:#}")
}

/// Where the agent finds its server if nothing names another one
pub fn usual_address(agent: BuiltIn) -> Address {
    match agent {
        BuiltIn::Claude => hotdesk_claude::usual_address(),
        BuiltIn::Antigravity => hotdesk_antigravity::usual_address(),
    }
}

/// The variables that name another server, for messages
pub fn server_variables(agent: BuiltIn) -> &'static str {
    match agent {
        BuiltIn::Claude => "ANTHROPIC_BASE_URL",
        BuiltIn::Antigravity => "GOOGLE_GEMINI_BASE_URL or AGY_LLM_GATEWAY_URL",
    }
}

/// The folders with the state of the agents in all profiles. Agents can write to them, also if this session has another
/// profile or none. They may not exist or be usable.
pub fn all(configuration: &Configuration, home: &Path) -> Vec<PathBuf> {
    let states = configuration.states.iter().flat_map(|state| {
        let Named {
            built_in,
            folder,
            is_own,
        } = state;
        let locate = |uses_host| Located::new(*built_in, home, folder.as_deref(), uses_host);
        // The variable of the host can be different in another terminal.
        [locate(false), locate(!is_own)]
    });
    let folders = states.flatten().map(|state| state.folder().to_owned());
    let mut folders: Vec<_> = folders.collect();
    folders.sort();
    folders.dedup();
    folders
}
