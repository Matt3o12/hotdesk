//! What differs between the agents. Everything else about one is in a crate of its own.
//!
//! Only this file knows all of them, apart from who offers their versions, see [`crate::agent::installer`]. The compiler asks
//! for a new agent nearly everywhere, but not in [`CLAIMS`] and in [`with_open_sandbox`].

use std::{ffi::OsString, mem, path::Path};

use anyhow::Result;
use hotdesk_agent_account::{Account, Address, Influence};
use hotdesk_config::BuiltIn;
use hotdesk_editor::Shortcut;
use hotdesk_extensions::{docker, nix};
use hotdesk_release::Wanted;
use hotdesk_rules::{Plan, Rule};
use hotdesk_variables::{Claims, matches_any, overlaps_any};

/// The core does not know which variables belong to a tool.
pub const CLAIMS: Claims = Claims {
    reserved: &[
        hotdesk_git::RESERVED,
        hotdesk_claude::RESERVED,
        hotdesk_antigravity::RESERVED,
    ],
    decided: &[hotdesk_claude::DECIDED, hotdesk_antigravity::DECIDED],
};

/// What is always true for an agent
pub struct Facts {
    /// What users and packages call its program
    pub program: &'static str,
    /// Reads which version the user wants. Not every vendor offers the same.
    pub parse: fn(&str) -> Result<Wanted>,
    /// How it opens an editor for the prompt
    pub shortcut: Shortcut,
    /// The variables that only mean something to it, and may contain a login
    decided: &'static [&'static str],
    /// What a variable, with its value, can change about where the conversations and the login go
    pub influence: fn(&str, &str) -> Option<Influence>,
    /// The variables that name another server
    pub server_variables: &'static [&'static str],
    /// Where it finds its server if nothing names another one
    pub usual_address: fn() -> Address,
    /// The files with the user's instructions for all projects, relative to the state
    pub instructions: &'static [&'static str],
    /// Whose state it is, for messages
    pub owner: &'static str,
    /// Whether hotdesk looks for the login before it prepares anything, because the agent would end without one. For
    /// others, [`Login::check`] has nothing to say, and nobody has to wait for it.
    pub needs_early_check_of_login: bool,
}

pub fn facts(agent: BuiltIn) -> Facts {
    match agent {
        BuiltIn::Claude => Facts {
            program: hotdesk_claude::PROGRAM,
            parse: hotdesk_claude_release::parse,
            shortcut: Shortcut {
                agent: "Claude",
                key: hotdesk_claude::EDITOR_KEY,
                extension: hotdesk_claude::PROMPT_EXTENSION,
                name: "hotdesk-claude",
            },
            decided: hotdesk_claude::DECIDED,
            influence: hotdesk_claude::influence,
            server_variables: &[hotdesk_claude::BASE_URL],
            usual_address: hotdesk_claude::usual_address,
            instructions: hotdesk_claude::INSTRUCTIONS,
            owner: "Claude's",
            needs_early_check_of_login: false,
        },
        BuiltIn::Antigravity => Facts {
            program: hotdesk_antigravity::PROGRAM,
            parse: hotdesk_antigravity_release::parse,
            shortcut: Shortcut {
                agent: "Antigravity",
                key: hotdesk_antigravity::EDITOR_KEY,
                extension: hotdesk_antigravity::PROMPT_EXTENSION,
                name: "hotdesk-antigravity",
            },
            decided: hotdesk_antigravity::DECIDED,
            influence: hotdesk_antigravity::influence,
            server_variables: &[
                hotdesk_antigravity::BASE_URL,
                hotdesk_antigravity::GATEWAY_URL,
            ],
            usual_address: hotdesk_antigravity::usual_address,
            instructions: hotdesk_antigravity::INSTRUCTIONS,
            owner: "Antigravity's",
            needs_early_check_of_login: true,
        },
    }
}

/// Whether a variable only means something to this agent, and may contain a login. Also for a pattern that only matches
/// such variables
pub fn decides(agent: BuiltIn, name: &str) -> bool {
    matches_any(&[facts(agent).decided], name)
}

/// Whether a pattern with a `*` at the end matches variables that only mean something to this agent.
pub fn overlaps(agent: BuiltIn, pattern: &str) -> bool {
    overlaps_any(facts(agent).decided, pattern)
}

/// Those of the environment that the agent gets because it understands them
pub fn forwarded(
    agent: BuiltIn,
    environment: Vec<(OsString, OsString)>,
) -> Vec<(String, OsString)> {
    let environment = environment.into_iter();
    match agent {
        BuiltIn::Claude => hotdesk_claude::forwarded(environment).collect(),
        BuiltIn::Antigravity => hotdesk_antigravity::forwarded(environment).collect(),
    }
}

/// The places in the VM that the agent always needs. `is_usual` only matters for Claude, see [`hotdesk_claude::places`].
pub fn places(agent: BuiltIn, is_usual: bool) -> Vec<Rule> {
    match agent {
        BuiltIn::Claude => hotdesk_claude::places(is_usual),
        BuiltIn::Antigravity => hotdesk_antigravity::places(),
    }
}

/// Adds what lets the agent's own sandbox for commands show what the VM shows. Returns what the user should know, too.
/// `current` is where the agent starts, and `has_docker` whether Docker is on.
pub fn with_open_sandbox(
    command: &[OsString],
    login: &Login,
    plan: &Plan,
    current: &Path,
    has_docker: bool,
) -> (Vec<OsString>, Vec<String>) {
    let (Login::Antigravity(section), Some((program, arguments))) = (login, command.split_first())
    else {
        return (command.to_vec(), Vec::new());
    };
    let mut shown = hotdesk_antigravity::Shown::new(plan, current);
    shown.readable.insert(nix::FOLDER.into());
    if has_docker {
        shown.writable.insert(docker::SOCKET.into());
    }
    let (arguments, warnings) = section.open_sandbox(arguments, &shown);
    let program = [program.clone()].into_iter();
    (program.chain(arguments).collect(), warnings)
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

    /// Writes what the agent needs into `new`, the folder of a state that only VMs use. `folder` is the one of the user without
    /// links, and `has` is whether the VM gets a variable that is not empty.
    pub fn fill(
        &self,
        new: &Path,
        folder: &Path,
        home: &Path,
        has: &dyn Fn(&str) -> Result<bool>,
    ) -> Result<()> {
        match self {
            Self::Claude(state) => {
                hotdesk_claude::fill(new, state, home, has(hotdesk_claude::TOKEN)?)
            }
            Self::Antigravity(_) => {
                hotdesk_antigravity::fill(new, folder, has(hotdesk_antigravity::KEY)?)
            }
        }
    }

    /// Creates the user's folder, given without links, and what the VM needs in it. Returns whether it is new.
    pub fn create(&self, folder: &Path) -> Result<bool> {
        match self {
            Self::Claude(_) => hotdesk_claude::create(folder),
            Self::Antigravity(_) => hotdesk_antigravity::create(folder),
        }
    }

    /// Whether the user has used the agent with this folder
    pub fn was_used(&self) -> bool {
        match self {
            Self::Claude(state) => state.folder.exists(),
            Self::Antigravity(state) => hotdesk_antigravity::was_used(&state.folder),
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_variable_belongs_to_one_agent() {
        for (agent, names) in [
            (
                BuiltIn::Claude,
                "ANTHROPIC_API_KEY CLAUDECODE CLAUDE_CODE_OAUTH_TOKEN CLAUDE_*",
            ),
            (
                BuiltIn::Antigravity,
                "AGY_CLI_X ANTIGRAVITY_X GEMINI_API_KEY GOOGLE_GEMINI_BASE_URL GEMINI_API_*",
            ),
        ] {
            for name in names.split(' ') {
                for other in BuiltIn::ALL {
                    assert_eq!(decides(other, name), other == agent, "{other} {name}");
                }
            }
        }
        for agent in BuiltIn::ALL {
            for name in ["GOOGLE_CLOUD_PROJECT", "A*", "PATH"] {
                assert!(!decides(agent, name), "{agent} {name}");
            }
            assert!(overlaps(agent, "A*") && !overlaps(agent, "RUST_*"));
        }
        assert!(overlaps(BuiltIn::Antigravity, "GOOGLE_*"));
        assert!(!overlaps(BuiltIn::Claude, "GOOGLE_*"));
    }
}
