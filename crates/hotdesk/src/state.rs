//! The folders in which the agents keep their state.

use std::path::{Path, PathBuf};

use anyhow::{Context, Error, Result};
use hotdesk_config::{BuiltIn, Instructions, Profiles, State as Named, StateChoice};
use hotdesk_folders::Folders;
use hotdesk_notice::notice;
use hotdesk_state_files::Kept;
use hotdesk_states::{Place, States};
use hotdesk_stored::InUse;

use crate::{
    configuration::Configuration,
    known_agents::{Located, facts},
    owners::sharing,
    settings::Settings,
};

/// Where the state for a session is
pub struct AgentState {
    /// The folder of the user that the settings come from
    pub located: Located,
    /// The same without links
    pub folder: PathBuf,
    keeping: Keeping,
    /// The global instructions for the VM, if they are not those of the host
    pub instructions: Option<Instructions>,
    /// What the user may not expect
    pub warning: Option<String>,
    /// Whether the agent also gets its variables from the environment of the host
    pub uses_host: bool,
}

/// Where the state stays, see [`Kept`]
enum Keeping {
    WithUser,
    ForVms {
        states: States,
        place: Place,
        /// Without links. It may not exist yet.
        content: PathBuf,
    },
    Lost,
}

/// All states that only VMs use
pub fn states(settings: &Settings) -> States {
    States::new(settings.states())
}

impl AgentState {
    /// Nothing without a profile.
    pub fn find(
        configuration: &Configuration,
        settings: &Settings,
        folders: &Folders,
    ) -> Result<Option<Self>> {
        let Some(profile) = &configuration.profile else {
            return Ok(None);
        };
        let agent = configuration.built_in;
        let uses_host = !profile.is_own;
        let owner = facts(agent).owner;
        let located = Located::new(agent, &settings.home, profile.folder(), uses_host)?;
        let folder = folders
            .state(located.folder())
            .with_context(|| format!("cannot use the folder with {owner} state"))?;
        let keeping = match &profile.state {
            None | Some(StateChoice::Folder(_)) => Keeping::WithUser,
            Some(StateChoice::Ephemeral) => Keeping::Lost,
            Some(StateChoice::Shared(key)) => {
                let states = states(settings);
                let place = Place {
                    owner: sharing(key, folders, &profile.name),
                    agent: agent.name().to_owned(),
                };
                let content = folders.own_state(&states.content(&place))?;
                Keeping::ForVms {
                    states,
                    place,
                    content,
                }
            }
        };
        let is_other = matches!(keeping, Keeping::WithUser) && folder != located.folder();
        let warning = is_other.then(|| {
            format!(
                "{owner} state in {} is {} in reality",
                located.folder().display(),
                folder.display()
            )
        });
        Ok(Some(Self {
            located,
            folder,
            keeping,
            instructions: profile.instructions.clone(),
            warning,
            uses_host,
        }))
    }

    pub fn kept(&self) -> Kept<'_> {
        match &self.keeping {
            Keeping::WithUser => Kept::WithUser,
            Keeping::ForVms { content, .. } => Kept::ForVms(content),
            Keeping::Lost => Kept::Lost,
        }
    }

    /// The folder on the host that the VM can write to, if there is one
    pub fn writable(&self) -> Option<&Path> {
        match self.kept() {
            Kept::WithUser => Some(&self.folder),
            Kept::ForVms(folder) => Some(folder),
            Kept::Lost => None,
        }
    }

    /// Makes a state ready that only VMs use, and creates it before that if it is missing. Nobody can delete it as long
    /// as the result exists. `has` is whether the session gets a variable that is not empty.
    pub fn open(&self, home: &Path, has: &dyn Fn(&str) -> Result<bool>) -> Result<Option<InUse>> {
        let Keeping::ForVms { states, place, .. } = &self.keeping else {
            return Ok(None);
        };
        let fill = |new: &Path| self.located.fill(new, &self.folder, home, has);
        let owner = facts(self.located.agent()).owner;
        let in_use = states
            .open(place, &fill)
            .with_context(|| format!("cannot use {owner} state for VMs"))?;
        Ok(Some(in_use))
    }

    /// Creates the folder of the user, and what the VM needs in it, if something is missing. Has to run before every
    /// session.
    pub fn create(&self) -> Result<()> {
        if self.kept() != Kept::WithUser {
            return Ok(());
        }
        if self.located.create(&self.folder)? {
            let folder = self.folder.display();
            let owner = facts(self.located.agent()).owner;
            notice(format!("created {folder} for {owner} state"));
        }
        Ok(())
    }
}

/// Whether the user has done anything with this profile. Everybody has one for each agent.
pub fn is_used(profiles: &Profiles, name: &str, home: &Path) -> bool {
    BuiltIn::from_name(name).is_none_or(|agent| was_used(agent, home))
        || profiles.is_configured(name)
}

/// Whether the user has used the agent on this computer, with its usual folder
fn was_used(agent: BuiltIn, home: &Path) -> bool {
    Located::new(agent, home, None, true).is_ok_and(|located| located.was_used())
}

/// What to say about a missing login if the session has a dev shell. Nobody knows its variables before it runs.
pub fn unless_dev_shell(error: &Error) -> String {
    format!("the agent only starts if the dev shell sets what is missing: {error:#}")
}

/// The folders of the user with the state of the agents in all profiles. Agents can write to them, also if this session has another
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
