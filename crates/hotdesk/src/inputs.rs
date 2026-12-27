//! Everything that a session gets from the host.

use std::{env, ffi::OsString, fmt::Write, fs, os::unix::ffi::OsStrExt, path::PathBuf};

use anyhow::{Context, Result};
use hotdesk_config::{BuiltIn, Config};
use hotdesk_folders::Folders;
use hotdesk_rules::{Plan, Rule};
use hotdesk_state_files::Programs;
use hotdesk_surroundings::Cache;
use hotdesk_variables::{Combined, Found, Wanted};

use crate::{
    agent::program,
    caches,
    files::{Files, Reader},
    settings::Settings,
    state::{AgentState, CLAIMS, Located, Login, Section, decides, places},
    trust::Trust,
};

/// Everything that a session gets, and what the user should know about it
pub struct Planned {
    pub plan: Plan,
    /// The variables in the plan without those of the agent, which can contain its login
    pub shared_variables: Vec<(String, OsString)>,
    /// A script that asks the agent at the end whether the user trusts the project
    pub trust_question: Option<OsString>,
    pub warnings: Vec<String>,
    /// Only certain if the programs of the dev shell were known
    pub uncertain_warnings: Vec<String>,
    pub login: Login,
}

/// What Git in the VM needs. Has to run Git on the host.
pub fn git(
    config: &Config,
    settings: &Settings,
    folders: &Folders,
    state: Option<&AgentState>,
) -> Result<hotdesk_git::Section> {
    let state = state.map(|state| state.folder.as_path());
    let reach = hotdesk_git::Reach {
        follow: &|path| folders.follow_to_copy(path, state),
        check_out_of_reach: &|path| folders.check_out_of_reach(path, state),
    };
    hotdesk_git::rules(
        &settings.git,
        &folders.repositories,
        config.git.copy_ignore.value,
        &reach,
    )
    .context("cannot find out who you are for Git")
}

pub struct Inputs<'a> {
    settings: &'a Settings,
    folders: &'a Folders,
    /// Missing for a shell without a profile
    state: Option<&'a AgentState>,
    extensions: Vec<Rule>,
    pub trust: Trust,
    git: Vec<Rule>,
    files: Files<'a>,
    caches: Vec<Rule>,
    reader: Reader<'a>,
    variables: Wanted<'a>,
}

impl<'a> Inputs<'a> {
    /// `git` are the rules of [`git`]. Preparing a dev shell can take minutes. This finds out before that whether the rest is possible.
    pub fn new(
        config: &'a Config,
        settings: &'a Settings,
        folders: &'a Folders,
        state: Option<&'a AgentState>,
        git: Vec<Rule>,
        extensions: Vec<Rule>,
    ) -> Result<Self> {
        let trust = Trust::new(settings, folders);
        let mut others = [folders.rules.clone(), git.clone()].concat();
        let reader = Reader::new(folders, state.map(|state| state.folder.as_path()));
        let variables = Wanted::new(&config.env, CLAIMS)?;
        variables.check_files(&|file, max| reader.open(file, max).map(drop))?;
        if !variables.is_empty() || config.files.active().next().is_some() {
            // The programs of the dev shell are missing, but they make no difference for places and names. The
            // secrets are not read yet.
            let found = variables.find(env::vars_os(), &|_, _| Ok(Vec::new()))?;
            let agent = agent(settings, folders, state, &[], &[], &trust.known(), &found)?;
            others.extend(agent.rules);
            let mut rules = [others.clone(), terminal()].concat();
            rules.retain(|rule| matches!(rule, Rule::Variable(..)));
            let plan = Plan::new(found.combine(rules).rules)?;
            hotdesk_ssh::check_variables(&plan.variables)?;
        }
        // What is in the state now does not decide about it, or the same configuration could fail later. The rules of the
        // agent say more about files next to the folder.
        let places = state.map(|state| places(state.located.agent(), false));
        let places = places.unwrap_or_default();
        others.extend(places.clone());
        let files = Files::new(config, reader, &settings.home, others)?;
        let caches = caches::rules(
            config,
            folders,
            &[git.clone(), files.places(), extensions.clone()].concat(),
        )?;
        // Without the other folders, because a project can be in the folder of the agent.
        Plan::new([places, caches.clone()].concat())?;
        Ok(Self {
            settings,
            folders,
            state,
            extensions,
            trust,
            git,
            files,
            caches,
            reader,
            variables,
        })
    }

    /// Fails if the agent does not have the login that its settings ask for. A dev shell could still set it.
    pub fn check_login(&self) -> Result<()> {
        match self.state.map(|state| state.located.agent()) {
            None | Some(BuiltIn::Claude) => Ok(()),
            Some(BuiltIn::Antigravity) => self.plan(&[], &[])?.login.check(),
        }
    }

    /// Reads the rest and combines everything. `programs` are those of the dev shell, and `installed` is what
    /// installs the agent.
    pub fn plan(&self, programs: &[String], installed: &[Rule]) -> Result<Planned> {
        let variables = self.variables.find(env::vars_os(), &|file, max| {
            self.reader.open(file, max)?.read()
        })?;
        let agent = agent(
            self.settings,
            self.folders,
            self.state,
            programs,
            &self.caches,
            &self.trust.known(),
            &variables,
        )?;
        let own = agent.rules.iter().filter_map(|rule| match rule {
            Rule::Variable(name, _) => Some(name.clone()),
            _ => None,
        });
        let own: Vec<_> = own.collect();
        let rules = [
            self.folders.rules.clone(),
            self.git.clone(),
            agent.rules,
            terminal(),
            self.files.rules()?,
            self.caches.clone(),
            self.extensions.clone(),
            installed.to_vec(),
        ]
        .concat();
        let Combined {
            mut rules,
            exact,
            off,
            matching,
        } = variables.combine(rules);
        rules.extend(hotdesk_dev_shell::priorities(&exact, &off, &matching));
        let plan = Plan::new(rules)?;
        let mut shared_variables = plan.variables.clone();
        shared_variables.retain(|(name, _)| {
            // What the user has set does not belong to the agent, unless it only means something there.
            let is_own = own.contains(name) && !exact.contains(name) && !matching.contains(name);
            !is_own && !BuiltIn::ALL.iter().any(|agent| decides(*agent, name))
        });
        let mut warnings = agent.warnings;
        if !plan.left_out.is_empty() {
            warnings.push(format!(
                "{} other worktrees cannot be read in the VM, because there are too many",
                plan.left_out.len()
            ));
        }
        Ok(Planned {
            plan,
            shared_variables,
            trust_question: agent.trust_question,
            warnings,
            uncertain_warnings: agent.uncertain_warnings,
            login: agent.login,
        })
    }
}

/// Also for a shell with a profile, which has the same environment as an agent. Without a profile, there is
/// nothing of the user in this. `programs` are those of the dev shell, and come before others with the same
/// name.
fn agent(
    settings: &Settings,
    folders: &Folders,
    state: Option<&AgentState>,
    programs: &[String],
    caches: &[Rule],
    trust: &hotdesk_claude::Trust,
    variables: &Found,
) -> Result<Section> {
    let caches: Vec<_> = caches
        .iter()
        .filter_map(|rule| match rule {
            Rule::Cache(cache) => Some(Cache {
                path: cache.target.clone(),
                is_shared: crate::caches::is_shared(&cache.key),
            }),
            _ => None,
        })
        .collect();
    let Some(AgentState {
        located,
        folder,
        uses_host,
        ..
    }) = state
    else {
        return Ok(hotdesk_claude::without_account(&caches).into());
    };
    let mut visible: Vec<_> = folders
        .rules
        .iter()
        .filter_map(|rule| match rule {
            Rule::Mount(mount) => Some(mount.source.clone()),
            _ => None,
        })
        .collect();
    visible.push(folder.clone());
    let environment = if *uses_host {
        variables.environment.clone()
    } else {
        variables.exact().collect()
    };
    let environment = environment.into_iter();
    let home = fs::canonicalize(&settings.home).unwrap_or_else(|_| settings.home.clone());
    // An image from somewhere else may not have this list.
    let mut of_image = fs::read_to_string(settings.image.join("programs")).unwrap_or_default();
    if !of_image.is_empty() {
        let _ = writeln!(of_image, "/usr/local/bin/{}", program(located.agent()));
    }
    let programs = Programs::new(&format!("{}\n{of_image}", programs.join("\n")));
    Ok(match located {
        Located::Claude(state) => {
            let host = hotdesk_claude::Host {
                home: &home,
                project: &folders.project,
                state: folder,
                visible: &visible,
                caches: &caches,
                programs: &programs,
            };
            hotdesk_claude::rules(state, &host, trust, environment, &variables.names())?.into()
        }
        Located::Antigravity(_) => {
            let host = hotdesk_antigravity::Host {
                home: &home,
                state: folder,
                visible: &visible,
                caches: &caches,
                programs: &programs,
            };
            hotdesk_antigravity::rules(&host, environment, &variables.names())?.into()
        }
    })
}

/// Only what a terminal needs. ssh passes on `TERM` itself.
fn terminal() -> Vec<Rule> {
    // The host's language is probably not installed in the VM.
    let mut rules = vec![
        Rule::Variable("LANG".to_owned(), "C.UTF-8".into()),
        Rule::Variable("EDITOR".to_owned(), "vim".into()),
    ];
    if let Some(zone) = time_zone() {
        rules.push(Rule::Variable("TZ".to_owned(), zone));
    }
    if let Some(value) = env::var_os("COLORTERM") {
        rules.push(Rule::Variable("COLORTERM".to_owned(), value));
    }
    rules
}

/// The name of the host's time zone, such as `Europe/Vienna`. The VM has its own data for it.
fn time_zone() -> Option<OsString> {
    if let Some(zone) = env::var_os("TZ").filter(|zone| !zone.is_empty()) {
        return (!zone.as_bytes().contains(&b':') && !zone.as_bytes().starts_with(b"/"))
            .then_some(zone);
    }
    let file = fs::read_link("/etc/localtime").ok()?;
    let mut parts = file.iter().skip_while(|part| *part != "zoneinfo");
    parts.next()?;
    Some(parts.collect::<PathBuf>().into()).filter(|zone: &OsString| !zone.is_empty())
}
