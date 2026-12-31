//! Everything that a session gets from the host.

use std::{
    collections::BTreeSet,
    env,
    ffi::OsString,
    fmt::Write,
    fs,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use hotdesk_config::{BuiltIn, Config, Entries, Instructions, Variable};
use hotdesk_folders::Folders;
use hotdesk_rules::{Plan, Rule};
use hotdesk_state_files::{Kept, Programs};
use hotdesk_stored::InUse;
use hotdesk_surroundings::Cache;
use hotdesk_variables::{Combined, Found, Wanted};

use crate::{
    agent_state::AgentState,
    caches,
    files::{Files, Reader},
    known_agents::{CLAIMS, Located, Login, Section, decides, facts, forwarded, places},
    settings::Settings,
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
    let state = state.and_then(AgentState::writable);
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

/// What the agent's part depends on
#[derive(Clone, Copy)]
struct Host<'a> {
    settings: &'a Settings,
    folders: &'a Folders,
    /// Missing for a shell without a profile
    state: Option<&'a AgentState>,
    reader: Reader<'a>,
}

pub struct Inputs<'a> {
    host: Host<'a>,
    extensions: Vec<Rule>,
    pub trust: Trust,
    git: Vec<Rule>,
    files: Files<'a>,
    caches: Vec<Rule>,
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
        let reader = Reader::new(folders, state.and_then(AgentState::writable));
        let host = Host {
            settings,
            folders,
            state,
            reader,
        };
        if let Some(state) = state {
            instructions(state, reader)?;
        }
        let variables = Wanted::new(&config.env, CLAIMS)?;
        variables.check_files(&|file, max| reader.open(file, max).map(drop))?;
        if !variables.is_empty() || config.files.active().next().is_some() {
            // The programs of the dev shell are missing, but they make no difference for places and names. The
            // secrets are not read yet.
            let found = variables.find(env::vars_os(), &|_, _| Ok(Vec::new()))?;
            let agent = agent(host, &[], &[], &trust.known(), &found)?;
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
            host,
            extensions,
            trust,
            git,
            files,
            caches,
            variables,
        })
    }

    /// Fails if the agent does not have the login that its settings ask for. A dev shell could still set it.
    pub fn check_login(&self) -> Result<()> {
        let is_needed =
            |state: &AgentState| facts(state.located.agent()).needs_early_check_of_login;
        if self.host.state.is_some_and(is_needed) {
            self.plan(&[], &[])?.login.check()?;
        }
        Ok(())
    }

    /// Makes the state ready if only VMs use it, see [`AgentState::open`]. Does nothing for one of the user.
    pub fn open_state(&self) -> Result<Option<InUse>> {
        let host = self.host;
        let Some(state) = host.state else {
            return Ok(None);
        };
        state.open(&host.settings.home, &|name| {
            // Nobody knows yet what the dev shell sets.
            let variables = self.plan(&[], &[])?.plan.variables;
            let mut variables = variables.iter();
            Ok(variables.any(|(other, value)| other == name && !value.is_empty()))
        })
    }

    /// Reads the rest and combines everything. `programs` are those of the dev shell, and `installed` is what
    /// installs it and the agent.
    pub fn plan(&self, programs: &[String], installed: &[Rule]) -> Result<Planned> {
        let host = self.host;
        let variables = self.variables.find(env::vars_os(), &|file, max| {
            host.reader.open(file, max)?.read()
        })?;
        let agent = agent(
            host,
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
            host.folders.rules.clone(),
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
    host: Host,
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
    let Host {
        settings,
        folders,
        state,
        reader,
    } = host;
    let Some(state) = state else {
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
    let AgentState {
        located,
        folder,
        uses_host,
        ..
    } = state;
    let kept = state.kept();
    if kept == Kept::WithUser {
        visible.push(folder.clone());
    }
    let environment = environment(variables, *uses_host).into_iter();
    let home = fs::canonicalize(&settings.home).unwrap_or_else(|_| settings.home.clone());
    // An image from somewhere else may not have this list.
    let mut of_image = fs::read_to_string(settings.image.join("programs")).unwrap_or_default();
    if !of_image.is_empty() {
        let _ = writeln!(
            of_image,
            "/usr/local/bin/{}",
            facts(located.agent()).program
        );
    }
    let programs = Programs::new(&format!("{}\n{of_image}", programs.join("\n")));
    let (instructions, warnings) = instructions(state, reader)?;
    let mut section: Section = match located {
        Located::Claude(state) => {
            let host = hotdesk_claude::Host {
                home: &home,
                project: &folders.project,
                state: folder,
                kept,
                instructions: instructions.as_deref(),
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
                kept,
                instructions: instructions.as_deref(),
                visible: &visible,
                caches: &caches,
                programs: &programs,
            };
            hotdesk_antigravity::rules(&host, environment, &variables.names())?.into()
        }
    };
    section.warnings.extend(warnings);
    Ok(section)
}

/// The variables in which the agent looks for its own
fn environment(variables: &Found, uses_host: bool) -> Vec<(OsString, OsString)> {
    if uses_host {
        variables.environment.clone()
    } else {
        variables.exact().collect()
    }
}

/// Which of these variables a session gets from the host if they are set there, because an entry, a pattern or the agent
/// passes them on. `agent` is the one of the profile, and whether it uses the environment of the host. This decides in the
/// same way as [`Inputs::plan`], but reads nothing. An exact name can be in here that the rules of the agent replace.
pub fn from_host(
    env: &Entries<Variable>,
    agent: Option<(BuiltIn, bool)>,
    names: &BTreeSet<&str>,
) -> Result<Vec<String>> {
    // Stands for every value of the host.
    const VALUE: &str = "from the host";
    let host = names.iter().map(|name| (name.into(), VALUE.into()));
    let found = Wanted::new(env, CLAIMS)?.find(host, &|_, _| Ok(Vec::new()))?;
    let own = agent.map(|(agent, uses_host)| forwarded(agent, environment(&found, uses_host)));
    let own = own.into_iter().flatten();
    let own = own.map(|(name, value)| Rule::Variable(name, value));
    let combined = found.combine(own.chain(terminal()).collect());
    let has_value = |name: &str| {
        let setting = env.0.get(name).and_then(|setting| setting.value.0.as_ref());
        matches!(setting, Some(Variable::Value(_) | Variable::File(_)))
    };
    let variables = combined.rules.into_iter().filter_map(|rule| match rule {
        Rule::Variable(name, value) if value == VALUE && !has_value(&name) => Some(name),
        _ => None,
    });
    let variables: BTreeSet<_> = variables.collect();
    Ok(variables.into_iter().collect())
}

/// Longer ones would be a mistake. An agent reads them in every conversation.
const MAX_INSTRUCTIONS: u64 = 1 << 20;

/// The user's instructions for all projects, if the agent does not find them itself, and what is wrong with them. Fails
/// if the user has chosen a file for the VM that cannot be used.
fn instructions(state: &AgentState, reader: Reader) -> Result<(Option<String>, Vec<String>)> {
    let read = |path: &Path| {
        let content = reader.open(path, MAX_INSTRUCTIONS)?.read()?;
        anyhow::Ok(String::from_utf8_lossy(&content).into_owned())
    };
    match &state.instructions {
        Some(Instructions::File(path)) => {
            let text = read(path).context("cannot copy the global instructions")?;
            return Ok((Some(text), Vec::new()));
        }
        Some(Instructions::Nothing) => return Ok((Some(String::new()), Vec::new())),
        None if state.kept() == Kept::WithUser => return Ok((None, Vec::new())),
        None => {}
    }
    let (mut texts, mut warnings) = (Vec::new(), Vec::new());
    for name in facts(state.located.agent()).instructions {
        let path = state.folder.join(name);
        if path.symlink_metadata().is_err() {
            continue;
        }
        match read(&path) {
            Ok(text) => texts.push(text),
            Err(error) => warnings.push(format!("your global instructions are missing: {error:#}")),
        }
    }
    Ok((Some(texts.join("\n")), warnings))
}

/// Only what a terminal needs. ssh passes on `TERM` itself.
fn terminal() -> Vec<Rule> {
    // The host's language is probably not installed in the VM.
    let mut rules = vec![Rule::Variable("LANG".to_owned(), "C.UTF-8".into())];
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
