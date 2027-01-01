//! The command line: which commands and options there are, and what they mean.

use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    net::Ipv4Addr,
    num::{NonZeroU16, NonZeroU32},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    str::FromStr,
    time::Duration,
};

use anyhow::{Result, ensure};
use clap::{CommandFactory, FromArgMatches, Parser, ValueHint};
use hotdesk_config::{Key, Memory};
use hotdesk_dev_shell::Choice;
use hotdesk_folders::Added;
use hotdesk_running::Name;

use crate::version;

pub const SHELL: &str = "shell";
/// Another name for the same command
pub const BASH: &str = "bash";

/// All commands. A profile cannot have the same name.
pub const COMMANDS: &[&str] = &[
    SHELL, BASH, "exec", "list", "forward", "config", "storage", "state", "projects", "update",
    "log", "doctor",
];

/// Whether a profile could not be started, because the name means something else.
pub fn is_command(name: &str) -> bool {
    COMMANDS.contains(&name)
}

/// Whether '--profile' has an effect on this command.
pub fn takes_profile(command: &str) -> bool {
    [SHELL, BASH, "config"].contains(&command)
}

fn is_shell(name: &OsStr) -> bool {
    name == SHELL || name == BASH
}

/// Start a coding agent in a disposable Linux VM
#[derive(Debug, Parser)]
#[command(
    version,
    override_usage = "hotdesk [OPTIONS] [PROFILE [AGENT ARGUMENTS...]]\n       hotdesk [OPTIONS] COMMAND",
    after_help = "Profiles:\n  claude       Claude Code\n  antigravity  Antigravity from Google. Also called 'agy'\n\n\
                  Without a name, the default profile starts, which is claude unless the configuration says something else.\n\
                  The global file, usually ~/.config/hotdesk/config.toml, can change or disable them, and add others.\n\
                  The options above belong before the profile or command. Everything after a profile goes to its agent\n\n\
                  Commands:\n  shell     Open a shell instead of an agent, or run a command. Options such as -c go to Bash. Also called 'bash'\n  \
                  exec      Run a command, or open another shell, in a running session\n  \
                  list      Show the running sessions, and how much CPU and memory they use\n  \
                  forward   Make a port of a running session available on this computer\n  \
                  config    Print the settings for a session here, and where each one comes from\n  \
                  storage   Show what hotdesk stores on this computer, or delete some of it\n  \
                  state     Show the states of agents that only VMs use, or delete some of them\n  \
                  projects  Show or change which project group a project belongs to\n  \
                  update    Install updates of the system for VMs and of the installed agents now\n  \
                  log       Show what hotdesk did in a session or in the background, and the log of the VM\n  \
                  doctor    Check this computer and the configuration without starting a VM",
    disable_help_subcommand = true
)]
#[expect(clippy::struct_excessive_bools, reason = "each one is an option")]
pub struct Cli {
    /// Open the shell with the settings and the login of this profile. Also for 'config'
    #[arg(long, value_name = "NAME")]
    profile: Option<String>,

    /// Name of the session, as 'hotdesk list' shows it [default: that of the project's folder]
    #[arg(long, value_name = "NAME", value_hint = ValueHint::Other)]
    pub name: Option<Name>,

    /// Memory of the VM, for example 512M or 8G [default: 4G, or half of what this
    /// computer has if that is less]
    #[arg(long, value_name = "SIZE")]
    pub memory: Option<Memory>,

    /// Number of CPUs of the VM [default: all of this computer except for two, but at most one for each
    /// 512M of memory]
    #[arg(long, value_name = "NUMBER", value_parser = cpus)]
    pub cpus: Option<NonZeroU32>,

    /// Make another folder available in the VM, at the same path. With :ro at the end, the VM can
    /// only read it
    #[arg(long, value_name = "FOLDER[:ro]", value_hint = ValueHint::DirPath)]
    add_dir: Vec<OsString>,

    /// Dev shell for the session: NAME, FOLDER or FOLDER#NAME of a flake, or none for the plain system. A name
    /// with a slash needs the #, as in .#a/b. After a folder, ?ref=BRANCH or ?rev=COMMIT chooses a version. The
    /// flake can also be on a server, as in github:owner/repo#NAME
    /// [default: that of the project, if it has one]
    #[arg(long, value_name = "SHELL", value_hint = ValueHint::DirPath)]
    pub dev_shell: Option<Choice>,

    /// Prepare the dev shell again, for example if it depends on something that hotdesk cannot notice, with
    /// 'dev-shell-refresh = "manual"', or for the newest commit of a flake on a server
    #[arg(long)]
    pub refresh_dev_shell: bool,

    /// Let programs in the VM run VMs of their own, like 'enable = true' in the section [kvm]
    #[arg(long)]
    pub kvm: bool,

    /// Run programs for Intel and AMD processors on a Mac, like 'enable = true' in the section [rosetta]
    #[arg(long)]
    pub rosetta: bool,

    /// Let programs in the VM use Docker, like 'enable = true' in the section [docker]
    #[arg(long)]
    pub docker: bool,

    /// Accept the settings in hotdesk.toml and hotdesk.local.toml for this session, without a question. For scripts
    #[arg(long)]
    pub accept_project_files: bool,

    // Everything from the first word on is kept as it is, including options and "--".
    #[command(subcommand)]
    task: Option<Task>,
}

/// Without any word, the default profile starts.
static DEFAULT: Task = Task::Start(Vec::new());

/// Which profile a session has
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted<'a> {
    /// None, as for a shell
    Nothing,
    /// The one that starts if the user names none
    Default,
    /// The user starts its agent by this name.
    Agent(Cow<'a, str>),
    /// Something else should have its settings.
    Settings(Cow<'a, str>),
}

/// Only for the settings of a profile, or of a shell
impl<'a> From<Option<&'a str>> for Wanted<'a> {
    fn from(name: Option<&'a str>) -> Self {
        name.map_or(Self::Nothing, |name| Self::Settings(name.into()))
    }
}

// What to do. Clap would show a comment for the documentation as the one for hotdesk itself.
#[derive(Debug, clap::Subcommand)]
pub enum Task {
    /// Run a command, or open another shell, in the VM of a running session
    #[command(
        hide = true,
        override_usage = "hotdesk exec [OPTIONS] [COMMAND [ARGUMENTS...]]"
    )]
    Exec {
        /// Name of the session, as 'hotdesk list' shows it [default: that of the current project]
        #[arg(long, value_name = "NAME", value_hint = ValueHint::Other)]
        vm: Option<String>,
        /// What to run, with its arguments. Without it, a shell opens
        #[arg(value_name = "COMMAND", trailing_var_arg = true, value_hint = ValueHint::AnyPath)]
        command: Vec<OsString>,
    },
    /// Show the running sessions, and how much CPU and memory they use
    #[command(hide = true)]
    List {
        /// Print JSON for scripts
        #[arg(long)]
        json: bool,
    },
    /// Make a port of a running session available on this computer, until Ctrl-C or the end of the session
    #[command(hide = true)]
    Forward {
        /// The port in the VM. Without one for this computer, it is the same there if possible. With an address of this
        /// computer, or 0.0.0.0 for all of them, anyone on the network can use it, too
        #[arg(value_name = "[[ADDRESS:]PORT:]PORT_IN_VM", value_hint = ValueHint::Other)]
        port: Forwarding,
        /// Name of the session, as 'hotdesk list' shows it [default: that of the current project]
        #[arg(long, value_name = "NAME", value_hint = ValueHint::Other)]
        vm: Option<String>,
    },
    /// Print the settings for a session here, and where each one comes from
    #[command(hide = true)]
    Config,
    /// Show what hotdesk stores on this computer, and the space that it takes
    #[command(hide = true)]
    Storage {
        #[command(subcommand)]
        action: Option<StorageAction>,
    },
    /// Show the states of agents that only VMs use, and the space that they take
    #[command(hide = true)]
    State {
        #[command(subcommand)]
        action: Option<StateAction>,
    },
    /// Show the project groups: which folders they have, and what you have answered
    #[command(hide = true)]
    Projects {
        #[command(subcommand)]
        action: Option<ProjectsAction>,
    },
    /// Install security updates in the system for VMs, and new versions of the installed agents, without waiting for the
    /// daily check
    #[command(hide = true)]
    Update {
        /// Go back to the system from before the last update instead. It is no longer updated automatically then, until
        /// you run 'hotdesk update' or hotdesk comes with a newer one
        #[arg(long)]
        rollback: bool,
    },
    /// Show what hotdesk did in the session of the current project, together with the system log of its VM. If none runs,
    /// this is about the last one
    #[command(hide = true, args_conflicts_with_subcommands = true)]
    Log {
        #[command(subcommand)]
        action: Option<LogAction>,
        #[command(flatten)]
        view: LogView,
    },
    /// Check this computer, the configuration and what it names, without starting a VM
    #[command(hide = true)]
    Doctor {
        /// Only check the contents of this file, as a global one, and nothing on this computer
        #[arg(long, value_name = "FILE", value_hint = ValueHint::FilePath)]
        config: Option<PathBuf>,
    },
    /// Run something in a new VM: the name of a profile or of the shell, with everything after it. See [`Program::new`]
    #[command(external_subcommand)]
    Start(Vec<OsString>),
}

#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum LogAction {
    /// Show the running sessions and where their logs are
    List {
        /// Also show ended sessions, and the logs of everything outside of sessions
        #[arg(long)]
        all: bool,
    },
}

/// Which messages to show
#[derive(Debug, Clone, Default, PartialEq, Eq, clap::Args)]
#[expect(clippy::struct_excessive_bools, reason = "each one is an option")]
pub struct LogView {
    /// Name of the session. If none with it runs, this is about the last one that had it
    #[arg(long, value_name = "NAME", conflicts_with_all = ["background", "all"], value_hint = ValueHint::Other)]
    pub vm: Option<String>,
    /// Show what happened outside of sessions, such as updates in the background
    #[arg(long, conflicts_with = "all")]
    pub background: bool,
    /// Show everything that hotdesk did, in all sessions and outside of them
    #[arg(long)]
    pub all: bool,
    /// Keep showing new messages, until the session ends
    #[arg(short, long)]
    pub follow: bool,
    /// Only show this many of the last lines
    #[arg(short = 'n', long, value_name = "NUMBER", value_hint = ValueHint::Other)]
    pub lines: Option<usize>,
    /// Only show what hotdesk did, and not the system log of the VM
    #[arg(long, conflicts_with = "journal")]
    pub host: bool,
    /// Only show the system log of the VM, which is gone when the session ends
    #[arg(long, conflicts_with_all = ["background", "all"])]
    pub journal: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum StorageAction {
    /// Show everything and the space that it takes. The same as without a command
    List,
    /// Delete what is stored for a project and its worktrees, or the caches of a profile or with a common key, without a
    /// question. Never deletes the states of agents. Sessions that still run keep their copies until they end
    Delete {
        #[command(flatten)]
        part: Part,
        /// Delete the caches that all projects with this key share, for example :global, and nothing of a project
        #[arg(long, value_name = "KEY", conflicts_with = "project", value_parser = shared_key)]
        key: Option<String>,
        /// Delete the caches with the key :profile that belong to this profile, and nothing of a project. 'shell' stands
        /// for sessions without a profile
        #[arg(long, value_name = "NAME", conflicts_with_all = ["project", "key"], value_hint = ValueHint::Other)]
        profile: Option<String>,
    },
    /// Find what is probably not needed any more, in all projects, and delete it after a question: everything for folders
    /// that no longer exist, and what was not used for a long time. Never deletes the states of agents
    Cleanup {
        #[command(flatten)]
        part: Part,
        /// How long something has to be unused, in days
        #[arg(long, value_name = "DAYS", default_value = "90d", value_hint = ValueHint::Other)]
        unused_for: Days,
        /// Delete it without a question
        #[arg(long, conflicts_with = "dry_run")]
        force: bool,
    },
}

/// Which part of everything that is stored
#[derive(Debug, Clone, PartialEq, Eq, clap::Args)]
pub struct Part {
    /// Only what belongs to the project with this folder, and to its worktrees, or to this address of a flake
    #[arg(long, value_name = "FOLDER", value_hint = ValueHint::DirPath)]
    pub project: Option<PathBuf>,
    /// Only this kind
    #[arg(long, value_name = "KIND")]
    pub only: Option<Only>,
    /// Only show what would be deleted
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Only {
    DevShells,
    Caches,
    Docker,
    NixBuilds,
}

/// As in `7d`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Days(u16);

impl Days {
    pub fn duration(self) -> Duration {
        Duration::from_hours(24 * u64::from(self.0))
    }
}

impl FromStr for Days {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let number = text.strip_suffix('d').and_then(|days| days.parse().ok());
        let days = number.filter(|days| *days > 0);
        days.map(Self)
            .ok_or("it has to be a number of days, for example 7d. The shortest time is 1d")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum StateAction {
    /// Show all states and the space that they take. The same as without a command
    List,
    /// Delete the states of a project and its worktrees, of a profile, or the one that all projects share, after a
    /// question. Not possible while a session uses one of them
    Delete {
        /// A folder in the project [default: the current one]
        #[arg(long, value_name = "FOLDER", value_hint = ValueHint::DirPath)]
        project: Option<PathBuf>,
        /// Delete the states that all projects share, and none of a project. The only possible key is :global
        #[arg(long, value_name = "KEY", conflicts_with = "project", value_parser = shared_state)]
        key: Option<String>,
        /// Delete the state with the key :profile that belongs to this profile, and none of a project
        #[arg(long, value_name = "NAME", conflicts_with_all = ["project", "key"], value_hint = ValueHint::Other)]
        profile: Option<String>,
        /// Only show what would be deleted
        #[arg(long)]
        dry_run: bool,
    },
}

/// A port in the VM, and the one that the user has chosen on the host
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Forwarding {
    pub vm: NonZeroU16,
    pub host: Option<NonZeroU16>,
    /// Others can reach it here, too. Only together with a port on the host
    pub address: Option<Ipv4Addr>,
}

impl FromStr for Forwarding {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let (rest, vm) = match text.rsplit_once(':') {
            Some((rest, vm)) => (Some(rest), vm),
            None => (None, text),
        };
        let (address, host) = match rest.and_then(|rest| rest.rsplit_once(':')) {
            Some((address, host)) => (Some(address), Some(host)),
            None => (None, rest),
        };
        if host.is_some_and(|host| host == "localhost" || host.parse::<Ipv4Addr>().is_ok()) {
            return Err("an address needs both ports, for example 0.0.0.0:3000:3000");
        }
        let port = |text: &str| {
            text.parse()
                .map_err(|_| "a port is a number from 1 to 65535, for example 3000 or 8080:3000")
        };
        Ok(Self {
            vm: port(vm)?,
            host: host.map(port).transpose()?,
            address: address.map(address_for_others).transpose()?.flatten(),
        })
    }
}

/// Nothing if it means `localhost`, which is always possible.
fn address_for_others(text: &str) -> Result<Option<Ipv4Addr>, &'static str> {
    if text == "localhost" {
        return Ok(None);
    }
    match text.parse::<Ipv4Addr>() {
        Ok(Ipv4Addr::LOCALHOST) => Ok(None),
        // Nobody else can reach the other addresses of the computer itself. Linux would also listen on those of groups,
        // although nobody can connect to them.
        Ok(address)
            if address.is_loopback() || address.is_multicast() || address.is_broadcast() =>
        {
            Err(
                "this address is not possible. An example is 0.0.0.0:3000:3000, for all IPv4 addresses of this computer",
            )
        }
        Ok(address) => Ok(Some(address)),
        Err(_) => Err(
            "an address is 'localhost' or an IPv4 address of this computer, for example 0.0.0.0:3000:3000",
        ),
    }
}

fn cpus(text: &str) -> Result<NonZeroU32, &'static str> {
    text.parse()
        .map_err(|_| "a whole number from 1 is needed, for example 4")
}

/// A key that does not belong to a project.
fn shared_key(text: &str) -> Result<String, String> {
    match text.parse()? {
        Key::Repo | Key::Worktree => Err(
            "these caches belong to a project. 'hotdesk storage delete' in the project, or with --project FOLDER, deletes them"
                .to_owned(),
        ),
        Key::Profile => Err(
            "these caches belong to a profile. 'hotdesk storage delete --profile NAME' deletes them".to_owned(),
        ),
        key @ (Key::Global | Key::Own(_)) => Ok(key.to_string()),
    }
}

/// The same for the state of an agent
pub fn shared_state(text: &str) -> Result<String, String> {
    match text.parse() {
        Ok(key @ Key::Global) => Ok(key.to_string()),
        Ok(Key::Repo | Key::Worktree) => Err(
            "these states belong to a project. 'hotdesk state delete' in the project, or with --project FOLDER, deletes them"
                .to_owned(),
        ),
        Ok(Key::Profile) => Err(
            "these states belong to a profile. 'hotdesk state delete --profile NAME' deletes them".to_owned(),
        ),
        Ok(Key::Own(_)) | Err(_) => Err("the only possible key is ':global'".to_owned()),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum ProjectsAction {
    /// Show the project groups. The same as without a command
    List,
    /// Remember to which group a project belongs
    Set {
        /// Name of the group, as in the section [project-groups] of the global file
        group: String,
        /// A folder in the project [default: the current one]
        #[arg(value_hint = ValueHint::DirPath)]
        folder: Option<PathBuf>,
    },
    /// Forget to which group a project belongs, and which project files you have accepted in all of its worktrees. hotdesk
    /// asks again when it has to know
    Forget {
        /// A folder in the project [default: the current one]
        #[arg(value_hint = ValueHint::DirPath)]
        folder: Option<PathBuf>,
        /// Only show what would be forgotten
        #[arg(long)]
        dry_run: bool,
    },
}

/// The command that opens a shell in a VM.
pub fn shell() -> Vec<OsString> {
    ["bash", "--login"].map(OsString::from).into()
}

/// What a new VM runs instead of an agent: a command as in `exec`, or a shell with these options.
fn in_shell(arguments: &[OsString]) -> Vec<OsString> {
    match arguments.first() {
        Some(first) if !first.as_bytes().starts_with(b"-") => {
            hotdesk_dev_shell::inside(arguments.to_vec())
        }
        _ => [&shell(), arguments].concat(),
    }
}

/// Runs in a VM.
#[derive(Debug, PartialEq, Eq)]
pub enum Program {
    /// The agent of the profile, with these arguments
    Agent(Vec<OsString>),
    /// This command, and no agent
    Shell(Vec<OsString>),
}

impl Program {
    /// `words` are those of [`Task::Start`].
    pub fn new(words: &[OsString]) -> Self {
        match words.split_first() {
            Some((name, arguments)) if is_shell(name) => Self::Shell(in_shell(arguments)),
            // Only the configuration knows which agent the profile starts.
            Some((_, arguments)) => Self::Agent(arguments.to_vec()),
            None => Self::Agent(Vec::new()),
        }
    }
}

impl Task {
    /// The first word that the user has typed for it
    fn name(&self) -> Cow<'_, str> {
        match self {
            Self::Exec { .. } => "exec",
            Self::List { .. } => "list",
            Self::Forward { .. } => "forward",
            Self::Config => "config",
            Self::Storage { .. } => "storage",
            Self::State { .. } => "state",
            Self::Projects { .. } => "projects",
            Self::Update { .. } => "update",
            Self::Log { .. } => "log",
            Self::Doctor { .. } => "doctor",
            Self::Start(words) => {
                return words.first().map_or_default(|name| name.to_string_lossy());
            }
        }
        .into()
    }
}

impl Cli {
    /// Ends the program if there is nothing to do, for example after the help.
    pub fn from_command_line() -> Self {
        let matches = Self::command().version(version::text()).get_matches();
        Self::from_arg_matches(&matches).unwrap_or_else(|error| error.exit())
    }

    pub fn added(&self) -> Vec<Added> {
        let added = |argument: &OsString| {
            let bytes = argument.as_bytes();
            let folder = bytes.strip_suffix(b":ro");
            Added {
                path: PathBuf::from(OsStr::from_bytes(folder.unwrap_or(bytes))),
                read_only: folder.is_some(),
                origin: None,
            }
        };
        self.add_dir.iter().map(added).collect()
    }

    /// The profile whose settings count
    pub fn profile(&self) -> Wanted<'_> {
        match (&self.profile, self.any_task()) {
            (Some(name), _) => Wanted::Settings(name.into()),
            (None, Task::Start(words)) => match words.first() {
                None => Wanted::Default,
                Some(name) if is_shell(name) => Wanted::Nothing,
                Some(name) => Wanted::Agent(name.to_string_lossy()),
            },
            (None, _) => Wanted::Nothing,
        }
    }

    fn any_task(&self) -> &Task {
        self.task.as_ref().unwrap_or(&DEFAULT)
    }

    /// What to do. Fails if the user could believe that an option has an effect on it.
    pub fn task(&self) -> Result<&Task> {
        let task = self.any_task();
        ensure!(
            self.name.is_none() || matches!(task, Task::Start(_)),
            "--name is only for a session that starts"
        );
        let name = task.name();
        ensure!(
            self.profile.is_none() || takes_profile(&name),
            "--profile is only for 'shell' and 'config'{}. 'hotdesk NAME' starts a profile",
            if self.task.is_some() {
                format!(", not for '{name}'")
            } else {
                String::new()
            }
        );
        Ok(task)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from([&["hotdesk"], args].concat())
    }

    fn words(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    fn program(cli: &Cli) -> Program {
        match cli.task().unwrap() {
            Task::Start(words) => Program::new(words),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn definition_is_valid() {
        let command = Cli::command();
        let names = command.get_subcommands().map(clap::Command::get_name);
        assert!(
            [SHELL, BASH]
                .into_iter()
                .chain(names)
                .eq(COMMANDS.iter().copied())
        );
        command.debug_assert();
    }

    #[test]
    fn help_and_version_are_known() {
        let kind = |args: &[&str]| parse(args).unwrap_err().kind();
        assert_eq!(kind(&["--help"]), ErrorKind::DisplayHelp);
        assert_eq!(kind(&["--version"]), ErrorKind::DisplayVersion);
    }

    #[test]
    fn everything_after_the_profile_belongs_to_the_agent() {
        let cli = parse(&[
            "--memory", "8G", "claude", "--memory", "1G", "--", "--help", "",
        ])
        .unwrap();
        assert_eq!(cli.memory.map(Memory::mib), Some(8192));
        let arguments = ["--memory", "1G", "--", "--help", ""];
        let arguments = arguments.map(OsString::from).into();
        assert_eq!(program(&cli), Program::Agent(arguments));
        let cli = parse(&["shell", "-c", "true"]).unwrap();
        let command = ["bash", "--login", "-c", "true"].map(OsString::from);
        assert_eq!(program(&cli), Program::Shell(command.into()));
    }

    #[test]
    fn everything_after_the_command_of_exec_belongs_to_it() {
        for (args, name, command) in [
            (&[] as &[&str], None, &[] as &[&str]),
            (&["--vm", "a"], Some("a"), &[]),
            (&["--vm=a", "make", "test"], Some("a"), &["make", "test"]),
            (&["make", "--vm", "a"], None, &["make", "--vm", "a"]),
            (&["make", "--help", "-h"], None, &["make", "--help", "-h"]),
            (&["make", "--", "", "-x"], None, &["make", "--", "", "-x"]),
            (&["--", "--vm", "a"], None, &["--vm", "a"]),
            (&["exec", "exec"], None, &["exec", "exec"]),
        ] {
            let cli = parse(&[&["exec"], args].concat()).unwrap();
            let Task::Exec { vm, command: found } = cli.task().unwrap() else {
                panic!("{args:?}");
            };
            assert_eq!((found, vm.as_deref()), (&words(command), name));
        }
        let error = parse(&["exec", "--help"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::DisplayHelp);
        for wrong in [&["exec", "--wrong"] as &[&str], &["exec", "--vm"]] {
            assert!(parse(wrong).is_err());
        }
    }

    #[test]
    fn storage_can_be_shown_and_deleted() {
        let action = |args: &[&str]| {
            let cli = parse(&[&["storage"], args].concat()).unwrap();
            match cli.task().unwrap() {
                Task::Storage { action } => action.clone(),
                _ => panic!("not the storage"),
            }
        };
        assert_eq!(action(&[]), None);
        assert_eq!(action(&["list"]), Some(StorageAction::List));
        let nothing = Part {
            project: None,
            only: None,
            dry_run: false,
        };
        let part = Part {
            project: Some("/a b".into()),
            only: Some(Only::NixBuilds),
            dry_run: true,
        };
        let delete = |part: &Part, key: Option<&str>, profile: Option<&str>| {
            Some(StorageAction::Delete {
                part: part.clone(),
                key: key.map(ToOwned::to_owned),
                profile: profile.map(ToOwned::to_owned),
            })
        };
        let all = ["--project", "/a b", "--only", "nix-builds", "--dry-run"];
        for (args, expected) in [
            (&[] as &[&str], delete(&nothing, None, None)),
            (&all, delete(&part, None, None)),
            (
                &["--key", ":global"],
                delete(&nothing, Some(":global"), None),
            ),
            (&["--key", "work"], delete(&nothing, Some("work"), None)),
            (&["--profile", "a"], delete(&nothing, None, Some("a"))),
        ] {
            assert_eq!(action(&[&["delete"], args].concat()), expected);
        }
        let error = |args: &[&str]| parse(&[&["storage", "delete"], args].concat()).unwrap_err();
        for (key, hint) in [
            (":repo", "'hotdesk storage delete' in the project"),
            (":worktree", "'hotdesk storage delete' in the project"),
            (":profile", "--profile NAME"),
            (":a", "Possible are"),
        ] {
            let error = error(&["--key", key]).to_string();
            assert!(error.contains(hint), "{error}");
        }
        for both in [
            &["--key", "work", "--project", "/a"],
            &["--profile", "work", "--project", "/a"],
            &["--profile", "work", "--key", "work"],
        ] {
            assert_eq!(error(both).kind(), ErrorKind::ArgumentConflict);
        }
        // A folder without an option could be a mistake.
        for wrong in [&["/a"] as &[&str], &["--only", "states"], &["--force"]] {
            error(wrong);
        }

        let cleanup = |part: &Part, days: u16, force: bool| {
            Some(StorageAction::Cleanup {
                part: part.clone(),
                unused_for: Days(days),
                force,
            })
        };
        assert_eq!(action(&["cleanup"]), cleanup(&nothing, 90, false));
        assert_eq!(action(&["cleanup", "--force"]), cleanup(&nothing, 90, true));
        let args = [&["cleanup", "--unused-for", "7d"], &all[..]].concat();
        assert_eq!(action(&args), cleanup(&part, 7, false));
        let error = |args: &[&str]| parse(&[&["storage", "cleanup"], args].concat()).unwrap_err();
        for wrong in ["0d", "7", "d", "-1d", "1h", "1.5d", ""] {
            let error = error(&[&format!("--unused-for={wrong}")]).to_string();
            assert!(error.contains("1d"), "{error}");
        }
        let both = error(&["--force", "--dry-run"]);
        assert_eq!(both.kind(), ErrorKind::ArgumentConflict);
    }

    #[test]
    fn states_can_be_shown_and_deleted() {
        let action = |args: &[&str]| match parse(args).unwrap().task().unwrap() {
            Task::State { action } => action.clone(),
            _ => panic!("not the states"),
        };
        let delete = |project: Option<&str>, key: Option<&str>, profile: Option<&str>| {
            Some(StateAction::Delete {
                project: project.map(PathBuf::from),
                key: key.map(ToOwned::to_owned),
                profile: profile.map(ToOwned::to_owned),
                dry_run: false,
            })
        };
        assert_eq!(action(&["state"]), None);
        assert_eq!(action(&["state", "list"]), Some(StateAction::List));
        for (args, expected) in [
            (&[] as &[&str], delete(None, None, None)),
            (&["--project", "/a b"], delete(Some("/a b"), None, None)),
            (&["--key", ":global"], delete(None, Some(":global"), None)),
            (&["--profile", "a"], delete(None, None, Some("a"))),
        ] {
            assert_eq!(action(&[&["state", "delete"], args].concat()), expected);
        }
        let error = |args: &[&str]| parse(&[&["state", "delete"], args].concat()).unwrap_err();
        for (key, hint) in [
            (":repo", "'hotdesk state delete' in the project"),
            (":profile", "--profile NAME"),
            (":ephemeral", "':global'"),
            ("own", "':global'"),
        ] {
            assert!(error(&["--key", key]).to_string().contains(hint));
        }
        let both = error(&["--key", ":global", "--project", "/a"]);
        assert_eq!(both.kind(), ErrorKind::ArgumentConflict);
        assert!(matches!(
            action(&["state", "delete", "--dry-run"]),
            Some(StateAction::Delete { dry_run: true, .. })
        ));
        assert!(parse(&["state", "cleanup"]).is_err());
    }

    #[test]
    fn answers_can_be_shown_and_changed() {
        let parse = |args: &[&str]| parse(&[&["projects"], args].concat());
        for args in [
            &[] as &[&str],
            &["list"],
            &["set", "work"],
            &["set", "work", "/a"],
            &["forget"],
            &["forget", "/a"],
            &["forget", "/a", "--dry-run"],
        ] {
            let cli = parse(args).unwrap();
            assert!(matches!(cli.task().unwrap(), Task::Projects { .. }));
        }
        assert!(parse(&["set"]).is_err());
    }

    #[test]
    fn options_have_an_effect_on_the_settings() {
        let cli = parse(&["--memory", "8G", "config"]).unwrap();
        assert!(matches!(cli.task().unwrap(), Task::Config));
        assert!(parse(&["config", "a"]).is_err());
    }

    #[test]
    fn a_single_file_can_be_checked() {
        let file = |args: &[&str]| match parse(args).unwrap().task().unwrap() {
            Task::Doctor { config } => config.clone(),
            _ => panic!("not the doctor"),
        };
        assert_eq!(file(&["--memory", "8G", "doctor"]), None);
        assert_eq!(file(&["doctor", "--config", "a"]), Some("a".into()));
        assert!(parse(&["doctor", "a"]).is_err());
        assert!(parse(&["doctor", "--config"]).is_err());
    }

    #[test]
    fn folders_can_be_added() {
        let cli = parse(&["--add-dir", "a", "--add-dir", "/b:ro", "shell"]).unwrap();
        let added = |path: &str, read_only| Added {
            path: path.into(),
            read_only,
            origin: None,
        };
        assert_eq!(cli.added(), [added("a", false), added("/b", true)]);
    }

    #[test]
    fn a_dev_shell_can_be_chosen() {
        let shell = |args: &[&str]| parse(args).unwrap().dev_shell;
        assert_eq!(shell(&["shell"]), None);
        assert_eq!(shell(&["--dev-shell", "none", "shell"]), Some(Choice::None));
        assert!(parse(&["--dev-shell", "", "shell"]).is_err());
    }

    #[test]
    fn an_extension_can_be_switched_on() {
        assert!(!parse(&["claude"]).unwrap().kvm);
        for start in ["claude", "work", "shell", "config"] {
            assert!(parse(&["--kvm", start]).unwrap().kvm);
            assert!(parse(&["--rosetta", start]).unwrap().rosetta);
        }
        // This one is for the agent.
        assert!(!parse(&["claude", "--kvm"]).unwrap().kvm);
        assert!(parse(&["--docker", "claude"]).unwrap().docker);
        assert!(!parse(&["claude", "--docker"]).unwrap().docker);
    }

    #[test]
    fn sessions_can_be_shown_and_named() {
        for (words, expected) in [(&["list"] as &[_], false), (&["list", "--json"], true)] {
            let cli = parse(words).unwrap();
            assert!(matches!(cli.task().unwrap(), Task::List { json } if *json == expected));
        }
        assert!(parse(&["list", "a"]).is_err());
        for start in ["shell", "claude"] {
            let cli = parse(&["--name", "a-1", start, "--name", "B"]).unwrap();
            assert_eq!(cli.name, Some("a-1".parse().unwrap()));
            assert!(cli.task().is_ok());
        }
        assert!(parse(&["--name", "A", "shell"]).is_err());
        for command in [
            "exec", "list", "config", "storage", "state", "projects", "update", "log", "doctor",
        ] {
            let cli = parse(&["--name", "a", command]).unwrap();
            assert!(cli.task().is_err(), "{command}");
        }
        let cli = parse(&["--name", "a", "forward", "1"]).unwrap();
        assert!(cli.task().is_err());
    }

    #[test]
    fn parts_of_the_log_can_be_chosen() {
        let view = |args: &[&str]| {
            let cli = parse(&[&["log"], args].concat()).unwrap();
            match cli.task().unwrap() {
                Task::Log { action: None, view } => view.clone(),
                _ => panic!("not the log"),
            }
        };
        assert_eq!(view(&[]), LogView::default());
        let expected = LogView {
            vm: Some("a".to_owned()),
            follow: true,
            lines: Some(0),
            journal: true,
            ..LogView::default()
        };
        assert_eq!(view(&["--vm", "a", "-f", "-n", "0", "--journal"]), expected);
        assert_eq!(
            view(&["--vm=a", "--follow", "--lines=0", "--journal"]),
            expected
        );
        assert!(view(&["--all", "--host"]).all && view(&["--background"]).background);
        for all in [false, true] {
            let args = [&["log", "list"], &["--all"][..usize::from(all)]].concat();
            let cli = parse(&args).unwrap();
            let task = cli.task().unwrap();
            let Task::Log {
                action: Some(LogAction::List { all: found }),
                ..
            } = task
            else {
                panic!("{task:?}");
            };
            assert_eq!(*found, all);
        }
        for wrong in [
            &["--vm", "a", "--all"] as &[&str],
            &["--vm", "a", "--background"],
            &["--all", "--background"],
            &["--host", "--journal"],
            &["--all", "--journal"],
            &["--background", "--journal"],
            &["-f", "list"],
            &["-n", "-1"],
            &["a"],
        ] {
            assert!(parse(&[&["log"], wrong].concat()).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn a_port_can_have_another_number_on_the_host() {
        let port = |number: u16| NonZeroU16::new(number).unwrap();
        for (text, host, vm) in [
            ("3000", None, 3000),
            ("8080:3000", Some(8080), 3000),
            ("3000:3000", Some(3000), 3000),
        ] {
            for (args, name) in [
                (&["forward", text][..], None),
                (&["forward", "--vm", "a", text], Some("a")),
                (&["forward", text, "--vm", "a"], Some("a")),
            ] {
                let cli = parse(args).unwrap();
                let Task::Forward {
                    port: found,
                    vm: session,
                } = cli.task().unwrap()
                else {
                    panic!("{args:?}");
                };
                assert_eq!((found.vm, found.host), (port(vm), host.map(port)));
                assert_eq!(session.as_deref(), name);
            }
        }
        for wrong in [
            "",
            "0",
            "65536",
            "a",
            "1:",
            ":1",
            "1:2:3",
            "0:1",
            "-1",
            "0.0.0.0",
            "0.0.0.0:1",
            "localhost:1",
            "0.0.0.0:1:",
            "0.0.0.0::1",
            "0.0.0.0:0:1",
            ":1:2",
            "::1:1:2",
            "[::1]:1:2",
            ":::1:2",
            "[::]:1:2",
            "::ffff:0.0.0.0:1:2",
            "example.org:1:2",
            "*:1:2",
            "127.0.0.2:1:2",
            "224.0.0.1:1:2",
            "255.255.255.255:1:2",
            "0.0.0.0:1:2:3",
        ] {
            assert!(parse(&["forward", wrong]).is_err(), "{wrong}");
        }
        assert!(parse(&["forward"]).is_err());
        let cli = parse(&["--profile", "a", "forward", "1"]).unwrap();
        assert!(cli.task().is_err());
    }

    #[test]
    fn a_port_can_be_open_to_others() {
        let find = |text: &str| text.parse::<Forwarding>();
        for (text, address) in [
            ("8080:3000", None),
            ("localhost:8080:3000", None),
            ("127.0.0.1:8080:3000", None),
            ("0.0.0.0:8080:3000", Some([0, 0, 0, 0])),
            ("192.168.1.20:8080:3000", Some([192, 168, 1, 20])),
        ] {
            let found = find(text).unwrap();
            assert_eq!(found.address, address.map(Ipv4Addr::from), "{text}");
            assert_eq!(found.host.map(NonZeroU16::get), Some(8080));
            assert_eq!(found.vm.get(), 3000);
        }
        for (text, reason) in [
            ("0.0.0.0:3000", "needs both ports"),
            ("localhost:3000", "needs both ports"),
            ("[::]:3000:3000", "IPv4 address"),
            ("my-computer:3000:3000", "IPv4 address"),
        ] {
            assert!(find(text).unwrap_err().contains(reason), "{text}");
        }
    }

    #[test]
    fn without_a_name_the_default_profile_starts() {
        for args in [&[] as &[&str], &["--memory", "2G"], &["--name", "a"]] {
            let cli = parse(args).unwrap();
            assert_eq!(program(&cli), Program::Agent(Vec::new()));
            assert_eq!(cli.profile(), Wanted::Default);
        }
        // Options of agents need the name.
        assert!(parse(&["--resume"]).is_err());
        let error = parse(&["--profile", "work"]).unwrap();
        let error = error.task().unwrap_err().to_string();
        assert!(error.contains("'hotdesk NAME' starts"), "{error}");
    }

    #[test]
    fn a_profile_is_a_name_or_an_option() {
        let is = |args: &[&str], expected: Wanted| {
            assert_eq!(parse(args).unwrap().profile(), expected, "{args:?}");
        };
        is(&["work", "--profile", "a"], Wanted::Agent("work".into()));
        is(&["shell", "--profile", "a"], Wanted::Nothing);
        is(&["config"], Wanted::Nothing);
        for command in ["shell", "config"] {
            let args = ["--profile", "work", command];
            is(&args, Wanted::Settings("work".into()));
            assert!(parse(&args).unwrap().task().is_ok());
        }
        for command in [
            "exec", "list", "storage", "state", "projects", "update", "log", "doctor", "claude",
            "work",
        ] {
            let cli = parse(&["--profile", "work", command]).unwrap();
            let error = cli.task().err().unwrap().to_string();
            assert!(error.contains(&format!("not for '{command}'")), "{error}");
        }
    }

    #[test]
    fn bash_is_another_name_for_shell() {
        let program = |args: &[&str]| program(&parse(args).unwrap());
        let arguments = ["-c", "shell"];
        let shell = program(&[&["shell"], &arguments[..]].concat());
        assert!(matches!(shell, Program::Shell(_)));
        assert_eq!(program(&[&["bash"], &arguments[..]].concat()), shell);
        assert_eq!(parse(&["bash"]).unwrap().profile(), Wanted::Nothing);
        let cli = parse(&["--profile", "work", "bash"]).unwrap();
        assert_eq!(cli.profile(), Wanted::Settings("work".into()));
        assert!(cli.task().is_ok());
    }

    #[test]
    fn a_shell_runs_commands_and_leaves_options_to_bash() {
        let command = |args: &[&str]| match program(&parse(args).unwrap()) {
            Program::Shell(command) => command,
            Program::Agent(_) => panic!("no shell"),
        };
        for name in ["shell", "bash"] {
            for options in [
                &[] as &[&str],
                &["-c", "git diff", "sh", "a b"],
                &["--norc"],
                &["--", "script.sh"],
                &["-"],
            ] {
                let expected = [&["bash", "--login"], options].concat();
                assert_eq!(command(&[&[name], options].concat()), expected);
            }
            for words in [
                &["git", "diff"] as &[&str],
                &["printf", "%s", " a  b ", "", "--", "--help"],
                &["bash", "-c", "true"],
                &[""],
            ] {
                let expected = words.iter().map(OsString::from).collect();
                let expected = hotdesk_dev_shell::inside(expected);
                assert_eq!(command(&[&[name], words].concat()), expected);
            }
        }
    }

    #[test]
    fn numbers_are_checked() {
        for (option, wrong, hint) in [
            ("--cpus", "0", "from 1"),
            ("--cpus", "a", "from 1"),
            ("--memory", "2", "for example 8G"),
        ] {
            let error = parse(&[option, wrong, "shell"]).unwrap_err().to_string();
            assert!(error.contains(hint), "{error}");
        }
    }
}
