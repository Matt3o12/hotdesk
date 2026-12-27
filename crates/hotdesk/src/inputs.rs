//! Everything that a session gets from the host.

use std::{
    env,
    ffi::OsString,
    fmt::Write,
    fs, mem,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use hotdesk_config::Config;
use hotdesk_folders::Folders;
use hotdesk_notice::notice;
use hotdesk_rules::{Plan, Rule};
use hotdesk_variables::{Claims, Combined, Found, Wanted};

use crate::{
    caches,
    configuration::Configuration,
    files::{Files, Reader},
    settings::Settings,
    trust::Trust,
};

/// Everything that a session gets, and what the user should know about it
pub struct Planned {
    pub plan: Plan,
    /// The variables in the plan without those of the agent, which can contain its login
    pub shared_variables: Vec<(String, OsString)>,
    /// A script that asks Claude at the end whether the user trusts the project
    pub trust_question: Option<OsString>,
    pub warnings: Vec<String>,
    /// Only certain if the programs of the dev shell were known
    pub uncertain_warnings: Vec<String>,
    /// What else is known about Claude. The rules and messages are no longer in it.
    pub claude: hotdesk_claude::Section,
}

/// The core does not know which variables belong to a tool.
pub const CLAIMS: Claims = Claims {
    reserved: &[hotdesk_git::RESERVED, hotdesk_claude::RESERVED],
    decided: &[hotdesk_claude::DECIDED],
};

/// What Git in the VM needs. Has to run Git on the host.
pub fn git(
    config: &Config,
    settings: &Settings,
    folders: &Folders,
    state: Option<&ClaudeState>,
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
    state: Option<&'a ClaudeState>,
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
        state: Option<&'a ClaudeState>,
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
            let claude = claude(settings, folders, state, &[], &[], &trust.known(), &found)?;
            others.extend(claude.rules);
            let mut rules = [others.clone(), terminal()].concat();
            rules.retain(|rule| matches!(rule, Rule::Variable(..)));
            let plan = Plan::new(found.combine(rules).rules)?;
            hotdesk_ssh::check_variables(&plan.variables)?;
        }
        let files = Files::new(config, reader, &settings.home, others)?;
        let caches = caches::rules(
            config,
            folders,
            &[git.clone(), files.places(), extensions.clone()].concat(),
        )?;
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

    /// Reads the rest and combines everything. `programs` are those of the dev shell, and `agent` is what installs the
    /// agent.
    pub fn plan(&self, programs: &[String], agent: &[Rule]) -> Result<Planned> {
        let variables = self.variables.find(env::vars_os(), &|file, max| {
            self.reader.open(file, max)?.read()
        })?;
        let mut claude = claude(
            self.settings,
            self.folders,
            self.state,
            programs,
            &self.caches,
            &self.trust.known(),
            &variables,
        )?;
        let own = claude.rules.iter().filter_map(|rule| match rule {
            Rule::Variable(name, _) => Some(name.clone()),
            _ => None,
        });
        let own: Vec<_> = own.collect();
        let rules = [
            self.folders.rules.clone(),
            self.git.clone(),
            mem::take(&mut claude.rules),
            terminal(),
            self.files.rules()?,
            self.caches.clone(),
            self.extensions.clone(),
            agent.to_vec(),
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
            // What the user has set does not belong to Claude, unless it only means something there.
            let is_own = own.contains(name) && !exact.contains(name) && !matching.contains(name);
            !is_own && !hotdesk_claude::decides(name)
        });
        let mut warnings = mem::take(&mut claude.warnings);
        if !plan.left_out.is_empty() {
            warnings.push(format!(
                "{} other worktrees cannot be read in the VM, because there are too many",
                plan.left_out.len()
            ));
        }
        Ok(Planned {
            plan,
            shared_variables,
            trust_question: claude.trust_question.take(),
            warnings,
            uncertain_warnings: mem::take(&mut claude.uncertain_warnings),
            claude,
        })
    }
}

/// Claude's state folder, and the same without links
pub struct ClaudeState {
    state: hotdesk_claude::State,
    pub folder: PathBuf,
    /// What the user may not expect
    pub warning: Option<String>,
    /// Whether Claude also gets its variables from the environment of the host
    uses_host: bool,
}

/// `named` is the folder that the profile names. `uses_host` is whether the environment of the host decides about
/// what the configuration does not name.
pub fn claude_state(
    settings: &Settings,
    folders: &Folders,
    named: Option<&Path>,
    uses_host: bool,
) -> Result<ClaudeState> {
    let state = hotdesk_claude::State::locate(&settings.home, named, uses_host)?;
    let folder = folders
        .state(&state.folder)
        .context("cannot use the folder with Claude's state")?;
    let warning = (folder != state.folder).then(|| {
        format!(
            "Claude's state in {} is {} in reality",
            state.folder.display(),
            folder.display()
        )
    });
    Ok(ClaudeState {
        state,
        folder,
        warning,
        uses_host,
    })
}

/// The folders with Claude's state of all profiles. Agents can write to them, also if this session has another
/// profile or none. They may not exist or be usable.
pub fn claude_states(configuration: &Configuration, home: &Path) -> Vec<PathBuf> {
    let locate = |named: &Option<PathBuf>, uses_host| {
        hotdesk_claude::State::locate(home, named.as_deref(), uses_host)
    };
    let states = configuration.states.iter().flat_map(|(named, is_own)| {
        // The variable of the host can be different in another terminal.
        [locate(named, false), locate(named, !is_own)]
    });
    states.flatten().map(|state| state.folder).collect()
}

impl ClaudeState {
    /// Creates the folder if it is missing.
    pub fn create(&self) -> Result<()> {
        if hotdesk_claude::create(&self.folder)? {
            let folder = self.folder.display();
            notice(format!("created {folder} for Claude's state"));
        }
        Ok(())
    }
}

/// Also for a shell with a profile, which has the same environment as an agent. Without a profile, there is
/// nothing of the user in this. `programs` are those of the dev shell, and come before others with the same
/// name.
fn claude(
    settings: &Settings,
    folders: &Folders,
    state: Option<&ClaudeState>,
    programs: &[String],
    caches: &[Rule],
    trust: &hotdesk_claude::Trust,
    variables: &Found,
) -> Result<hotdesk_claude::Section> {
    let caches: Vec<_> = caches
        .iter()
        .filter_map(|rule| match rule {
            Rule::Cache(cache) => Some(hotdesk_claude::Cache {
                path: cache.target.clone(),
                is_shared: crate::caches::is_shared(&cache.key),
            }),
            _ => None,
        })
        .collect();
    let Some(ClaudeState {
        state,
        folder,
        uses_host,
        ..
    }) = state
    else {
        return Ok(hotdesk_claude::without_account(&caches));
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
    let home = fs::canonicalize(&settings.home).unwrap_or_else(|_| settings.home.clone());
    // An image from somewhere else may not have this list.
    let mut of_image = fs::read_to_string(settings.image.join("programs")).unwrap_or_default();
    if !of_image.is_empty() {
        let _ = writeln!(of_image, "/usr/local/bin/{}", hotdesk_claude::PROGRAM);
    }
    let programs = format!("{}\n{of_image}", programs.join("\n"));
    hotdesk_claude::rules(
        state,
        &hotdesk_claude::Host {
            home: &home,
            project: &folders.project,
            state: folder,
            visible: &visible,
            caches: &caches,
            programs: &hotdesk_claude::Programs::new(&programs),
        },
        trust,
        environment.into_iter(),
        &variables.names(),
    )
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
