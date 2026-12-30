use std::{
    borrow::Cow,
    ffi::{OsStr, OsString},
    net::Ipv4Addr,
    num::{NonZeroU16, NonZeroU32},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    str::FromStr,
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
    SHELL, BASH, "exec", "list", "forward", "config", "cache", "state", "projects", "update",
    "doctor",
];

/// Whether a profile could not be started, because the name means something else.
pub fn is_command(name: &str) -> bool {
    COMMANDS.contains(&name)
}

fn is_shell(name: &OsStr) -> bool {
    name == SHELL || name == BASH
}

/// Start a coding agent in a disposable Linux VM
#[derive(Debug, Parser)]
#[command(
    version,
    arg_required_else_help = true,
    override_usage = "hotdesk [OPTIONS] PROFILE [AGENT ARGUMENTS...]\n       hotdesk [OPTIONS] COMMAND",
    after_help = "Profiles:\n  claude       Claude Code\n  antigravity  Antigravity from Google\n\n\
                  The global file can change or disable them, and add others\n\n\
                  Commands:\n  shell     Open a shell instead of an agent. Its arguments go to Bash. Also called 'bash'\n  \
                  exec      Run a command, or open another shell, in a running session\n  \
                  list      Show the running sessions\n  \
                  forward   Make a port of a running session available on this computer\n  \
                  config    Print the settings for a session here, and where each one comes from\n  \
                  cache     Show all caches, or delete some of them\n  \
                  state     Show the states of agents that only VMs use, or delete some of them\n  \
                  projects  Show or change which project group a project belongs to\n  \
                  update    Install updates of the system for VMs and of the installed agents now\n  \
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

    /// Memory of the VM, for example 512M or 8G [default: 2G]
    #[arg(long, value_name = "SIZE")]
    pub memory: Option<Memory>,

    /// Number of CPUs of the VM [default: 4, or all if there are fewer]
    #[arg(long, value_name = "NUMBER")]
    pub cpus: Option<NonZeroU32>,

    /// Make another folder available in the VM, at the same path. With :ro at the end, the VM can
    /// only read it
    #[arg(long, value_name = "FOLDER[:ro]", value_hint = ValueHint::DirPath)]
    add_dir: Vec<OsString>,

    /// Dev shell for the session: NAME, FOLDER or FOLDER#NAME of a flake, or none for the plain system. A name
    /// with a slash needs the #, as in .#a/b. After a folder, ?ref=BRANCH or ?rev=COMMIT chooses a version
    /// [default: that of the project, if it has one]
    #[arg(long, value_name = "SHELL", value_hint = ValueHint::DirPath)]
    pub dev_shell: Option<Choice>,

    /// Prepare the dev shell again, for example if it depends on something that hotdesk cannot notice, or with
    /// 'dev-shell-refresh = "manual"'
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
    start: Start,
}

#[derive(Debug, clap::Subcommand)]
enum Start {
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
    /// Show the running sessions
    #[command(hide = true)]
    List,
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
    /// Show all caches and the space that they take
    #[command(hide = true)]
    Cache {
        #[command(subcommand)]
        action: Option<CacheAction>,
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
    /// Check this computer, the configuration and what it names, without starting a VM
    #[command(hide = true)]
    Doctor {
        /// Only check the contents of this file, as a global one, and nothing on this computer
        #[arg(long, value_name = "FILE", value_hint = ValueHint::FilePath)]
        config: Option<PathBuf>,
    },
    #[command(external_subcommand)]
    Name(Vec<OsString>),
}

#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum CacheAction {
    /// Show all caches and the space that they take. The same as without a command
    List,
    /// Delete the caches of a project and its worktrees, of a profile, or those with a common key. Sessions that still
    /// run keep their copies until they end
    Delete {
        /// A folder in the project [default: the current one]
        #[arg(value_hint = ValueHint::DirPath)]
        folder: Option<PathBuf>,
        /// Delete the caches that all projects with this key share, for example :global, and none of a project
        #[arg(long, value_name = "KEY", conflicts_with = "folder", value_parser = shared_key)]
        key: Option<String>,
        /// Delete the caches with the key :profile that belong to this profile, and none of a project. 'shell' stands for
        /// sessions without a profile
        #[arg(long, value_name = "NAME", conflicts_with_all = ["folder", "key"], value_hint = ValueHint::Other)]
        profile: Option<String>,
    },
    /// Delete the caches of projects and worktrees that no longer exist
    Cleanup(How),
}

#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum StateAction {
    /// Show all states and the space that they take. The same as without a command
    List,
    /// Delete the states of a project and its worktrees, of a profile, or the one that all projects share, after a
    /// question. Not possible while a session uses one of them
    Delete {
        /// A folder in the project [default: the current one]
        #[arg(value_hint = ValueHint::DirPath)]
        folder: Option<PathBuf>,
        /// Delete the states that all projects share, and none of a project. The only possible key is :global
        #[arg(long, value_name = "KEY", conflicts_with = "folder", value_parser = shared_state)]
        key: Option<String>,
        /// Delete the state with the key :profile that belongs to this profile, and none of a project
        #[arg(long, value_name = "NAME", conflicts_with_all = ["folder", "key"], value_hint = ValueHint::Other)]
        profile: Option<String>,
    },
}

/// Whether to clean up
#[derive(Debug, Clone, PartialEq, Eq, clap::Args)]
#[group(required = true, multiple = false)]
pub struct How {
    /// Only show what would be removed
    #[arg(long)]
    pub dry: bool,
    /// Remove it
    #[arg(long)]
    force: bool,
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

/// A key that does not belong to a project.
fn shared_key(text: &str) -> Result<String, String> {
    match text.parse()? {
        Key::Repo | Key::Worktree => Err(
            "these caches belong to a project. 'hotdesk cache delete' in the project, or with its folder, deletes them"
                .to_owned(),
        ),
        Key::Profile => Err(
            "these caches belong to a profile. 'hotdesk cache delete --profile NAME' deletes them".to_owned(),
        ),
        key @ (Key::Global | Key::Own(_)) => Ok(key.to_string()),
    }
}

/// The same for the state of an agent
fn shared_state(text: &str) -> Result<String, String> {
    match text.parse() {
        Ok(key @ Key::Global) => Ok(key.to_string()),
        Ok(Key::Repo | Key::Worktree) => Err(
            "these states belong to a project. 'hotdesk state delete' in the project, or with its folder, deletes them"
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
    },
    /// Remove what you have answered for folders that no longer exist
    Cleanup(How),
}

/// The command that opens a shell in a VM.
pub fn shell() -> Vec<OsString> {
    ["bash", "--login"].map(OsString::from).into()
}

/// Runs in a VM.
#[derive(Debug, PartialEq, Eq)]
pub enum Program {
    /// The agent of the profile, with these arguments
    Agent(Vec<OsString>),
    /// This command, and no agent
    Shell(Vec<OsString>),
}

/// What to do.
pub enum Task<'a> {
    Run(Program),
    /// Run a command in a running session, or open a shell if it is empty. The text is the name of the session.
    Exec(&'a [OsString], Option<&'a str>),
    /// Show the running sessions.
    List,
    /// Make a port available. The text is the name of the session.
    Forward(Forwarding, Option<&'a str>),
    /// Show the settings.
    Config,
    /// Look after the caches. Without an action, show them.
    Cache(Option<&'a CacheAction>),
    /// Look after the states that only VMs use. Without an action, show them.
    State(Option<&'a StateAction>),
    /// Look after the groups of projects. Without an action, show them.
    Projects(Option<&'a ProjectsAction>),
    /// Update everything, or go back to an older system.
    Update(bool),
    /// Check everything, or only the contents of a file.
    Doctor(Option<&'a Path>),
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

    /// The profile whose settings count, and whether an agent was started by this name.
    pub fn profile(&self) -> Option<(Cow<'_, str>, bool)> {
        match (&self.profile, &self.start) {
            (Some(name), _) => Some((name.into(), false)),
            (None, Start::Name(words)) => match words.first() {
                Some(name) if is_shell(name) => None,
                name => Some((
                    name.map(|name| name.to_string_lossy()).unwrap_or_default(),
                    true,
                )),
            },
            (None, _) => None,
        }
    }

    pub fn task(&self) -> Result<Task<'_>> {
        ensure!(
            self.name.is_none() || matches!(self.start, Start::Name(_)),
            "--name is only for a session that starts"
        );
        let words = match &self.start {
            Start::Exec { vm, command } => {
                self.refuse_profile("exec")?;
                return Ok(Task::Exec(command, vm.as_deref()));
            }
            Start::List => {
                self.refuse_profile("list")?;
                return Ok(Task::List);
            }
            Start::Forward { port, vm } => {
                self.refuse_profile("forward")?;
                return Ok(Task::Forward(*port, vm.as_deref()));
            }
            Start::Config => return Ok(Task::Config),
            Start::Cache { action } => {
                self.refuse_profile("cache")?;
                return Ok(Task::Cache(action.as_ref()));
            }
            Start::State { action } => {
                self.refuse_profile("state")?;
                return Ok(Task::State(action.as_ref()));
            }
            Start::Projects { action } => {
                self.refuse_profile("projects")?;
                return Ok(Task::Projects(action.as_ref()));
            }
            Start::Update { rollback } => {
                self.refuse_profile("update")?;
                return Ok(Task::Update(*rollback));
            }
            Start::Doctor { config } => {
                self.refuse_profile("doctor")?;
                return Ok(Task::Doctor(config.as_deref()));
            }
            Start::Name(words) => words,
        };
        let (name, arguments) = words
            .split_first()
            .unwrap_or((const { &OsString::new() }, &[]));
        Ok(Task::Run(if is_shell(name) {
            Program::Shell([&shell(), arguments].concat())
        } else {
            self.refuse_profile(&name.to_string_lossy())?;
            // Only the configuration knows which agent the profile starts.
            Program::Agent(arguments.to_vec())
        }))
    }

    /// The user could believe that the profile has an effect.
    fn refuse_profile(&self, name: &str) -> Result<()> {
        ensure!(
            self.profile.is_none(),
            "--profile is only for 'shell' and 'config', not for '{name}'. 'hotdesk NAME' starts a profile"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from([&["hotdesk"], args].concat())
    }

    #[test]
    fn definition_is_valid() {
        Cli::command().debug_assert();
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
        let Task::Run(program) = cli.task().unwrap() else {
            panic!("no program");
        };
        let arguments = ["--memory", "1G", "--", "--help", ""];
        let arguments = arguments.map(OsString::from).into();
        assert_eq!(program, Program::Agent(arguments));
        let cli = parse(&["shell", "-c", "true"]).unwrap();
        let Task::Run(program) = cli.task().unwrap() else {
            panic!("no program");
        };
        let command = ["bash", "--login", "-c", "true"].map(OsString::from);
        assert_eq!(program, Program::Shell(command.into()));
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
            let Task::Exec(found, session) = cli.task().unwrap() else {
                panic!("{args:?}");
            };
            assert_eq!(
                (found, session),
                (
                    &command.iter().map(OsString::from).collect::<Vec<_>>()[..],
                    name
                )
            );
        }
        let error = parse(&["exec", "--help"]).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::DisplayHelp);
        for wrong in [&["exec", "--wrong"] as &[&str], &["exec", "--vm"]] {
            assert!(parse(wrong).is_err());
        }
    }

    #[test]
    fn caches_can_be_shown_and_deleted() {
        let action = |args: &[&str]| match parse(args).unwrap().task().unwrap() {
            Task::Cache(action) => action.cloned(),
            _ => panic!("not the caches"),
        };
        assert_eq!(action(&["cache"]), None);
        let delete = |folder: Option<&str>| {
            let folder = folder.map(PathBuf::from);
            Some(CacheAction::Delete {
                folder,
                key: None,
                profile: None,
            })
        };
        assert_eq!(action(&["cache", "delete"]), delete(None));
        assert_eq!(action(&["cache", "delete", "/a b"]), delete(Some("/a b")));
        assert_eq!(action(&["cache", "list"]), Some(CacheAction::List));
        for key in [":global", "work"] {
            let expected = CacheAction::Delete {
                folder: None,
                key: Some(key.to_owned()),
                profile: None,
            };
            assert_eq!(action(&["cache", "delete", "--key", key]), Some(expected));
        }
        let expected = CacheAction::Delete {
            folder: None,
            key: None,
            profile: Some("work".to_owned()),
        };
        let found = action(&["cache", "delete", "--profile", "work"]);
        assert_eq!(found, Some(expected));
        let error = |args: &[&str]| parse(&[&["cache", "delete"], args].concat()).unwrap_err();
        for key in [":repo", ":worktree"] {
            let error = error(&["--key", key]).to_string();
            assert!(
                error.contains("'hotdesk cache delete' in the project"),
                "{error}"
            );
        }
        let of_profile = error(&["--key", ":profile"]).to_string();
        assert!(of_profile.contains("--profile NAME"), "{of_profile}");
        assert!(error(&["--key", ":a"]).to_string().contains("Possible are"));
        for both in [
            ["--key", "work", "/a"].as_slice(),
            &["--profile", "work", "/a"],
            &["--profile", "work", "--key", "work"],
        ] {
            assert_eq!(error(both).kind(), ErrorKind::ArgumentConflict);
        }
        assert!(parse(&["cache", "remove"]).is_err());
    }

    #[test]
    fn states_can_be_shown_and_deleted() {
        let action = |args: &[&str]| match parse(args).unwrap().task().unwrap() {
            Task::State(action) => action.cloned(),
            _ => panic!("not the states"),
        };
        let delete = |folder: Option<&str>, key: Option<&str>, profile: Option<&str>| {
            Some(StateAction::Delete {
                folder: folder.map(PathBuf::from),
                key: key.map(ToOwned::to_owned),
                profile: profile.map(ToOwned::to_owned),
            })
        };
        assert_eq!(action(&["state"]), None);
        assert_eq!(action(&["state", "list"]), Some(StateAction::List));
        for (args, expected) in [
            (&[] as &[&str], delete(None, None, None)),
            (&["/a b"], delete(Some("/a b"), None, None)),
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
        let both = error(&["--key", ":global", "/a"]);
        assert_eq!(both.kind(), ErrorKind::ArgumentConflict);
        assert!(parse(&["state", "cleanup"]).is_err());
    }

    #[test]
    fn cleaning_up_needs_a_decision() {
        for command in ["cache", "projects"] {
            for (args, is_valid) in [
                (&["--dry"] as &[&str], true),
                (&["--force"], true),
                (&[], false),
                (&["--dry", "--force"], false),
            ] {
                let args = [&[command, "cleanup"], args].concat();
                assert_eq!(parse(&args).is_ok(), is_valid, "{args:?}");
            }
        }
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
            &["cleanup", "--dry"],
        ] {
            let cli = parse(args).unwrap();
            assert!(matches!(cli.task().unwrap(), Task::Projects(_)));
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
            Task::Doctor(file) => file.map(Path::to_owned),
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
        let cli = parse(&["list"]).unwrap();
        assert!(matches!(cli.task().unwrap(), Task::List));
        assert!(parse(&["list", "a"]).is_err());
        for start in ["shell", "claude"] {
            let cli = parse(&["--name", "a-1", start, "--name", "B"]).unwrap();
            assert_eq!(cli.name, Some("a-1".parse().unwrap()));
            assert!(cli.task().is_ok());
        }
        assert!(parse(&["--name", "A", "shell"]).is_err());
        for command in [
            "exec", "list", "config", "cache", "state", "projects", "update", "doctor",
        ] {
            let cli = parse(&["--name", "a", command]).unwrap();
            assert!(cli.task().is_err(), "{command}");
        }
        let cli = parse(&["--name", "a", "forward", "1"]).unwrap();
        assert!(cli.task().is_err());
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
                let Task::Forward(found, session) = cli.task().unwrap() else {
                    panic!("{args:?}");
                };
                assert_eq!((found.vm, found.host), (port(vm), host.map(port)));
                assert_eq!(session, name);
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
    fn a_name_is_missing() {
        assert!(parse(&["--memory", "2G"]).is_err());
    }

    #[test]
    fn a_profile_is_a_name_or_an_option() {
        let profile = |args: &[&str]| {
            let cli = parse(args).unwrap();
            let profile = cli.profile();
            profile.map(|(name, is_agent)| (name.into_owned(), is_agent))
        };
        assert_eq!(
            profile(&["work", "--profile", "a"]),
            Some(("work".into(), true))
        );
        assert_eq!(profile(&["shell", "--profile", "a"]), None);
        assert_eq!(profile(&["config"]), None);
        for command in ["shell", "config"] {
            let args = ["--profile", "work", command];
            assert_eq!(profile(&args), Some(("work".into(), false)));
            assert!(parse(&args).unwrap().task().is_ok());
        }
        for command in [
            "exec", "list", "cache", "state", "projects", "update", "doctor", "claude", "work",
        ] {
            let cli = parse(&["--profile", "work", command]).unwrap();
            let error = cli.task().err().unwrap().to_string();
            assert!(error.contains(&format!("not for '{command}'")), "{error}");
        }
    }

    #[test]
    fn bash_is_another_name_for_shell() {
        let program = |args: &[&str]| match parse(args).unwrap().task().unwrap() {
            Task::Run(program) => program,
            _ => panic!("no program"),
        };
        let arguments = ["-c", "shell"];
        let shell = program(&[&["shell"], &arguments[..]].concat());
        assert!(matches!(shell, Program::Shell(_)));
        assert_eq!(program(&[&["bash"], &arguments[..]].concat()), shell);
        assert_eq!(parse(&["bash"]).unwrap().profile(), None);
        let cli = parse(&["--profile", "work", "bash"]).unwrap();
        assert_eq!(cli.profile(), Some(("work".into(), false)));
        assert!(cli.task().is_ok());
    }

    #[test]
    fn numbers_are_checked() {
        for wrong in [["--cpus", "0"], ["--cpus", "a"], ["--memory", "2"]] {
            assert!(parse(&[&wrong[..], &["shell"]].concat()).is_err());
        }
    }
}
