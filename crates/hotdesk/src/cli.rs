use std::{
    ffi::{OsStr, OsString},
    num::{NonZero, NonZeroU64},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    str::FromStr,
    thread::available_parallelism,
};

use anyhow::{Result, bail};
use clap::Parser;
use hotdesk_dev_shell::Choice;
use hotdesk_folders::Added;

/// Start a coding agent in a disposable Linux VM
#[derive(Debug, Parser)]
#[command(
    version,
    arg_required_else_help = true,
    override_usage = "hotdesk [OPTIONS] PROFILE [AGENT ARGUMENTS...]\n       hotdesk [OPTIONS] COMMAND",
    after_help = "Profiles:\n  claude  Claude Code\n\n\
                  Commands:\n  shell   Open a shell instead of an agent. Its arguments go to Bash\n  \
                  cache   Show the caches of all projects, or delete those of one",
    disable_help_subcommand = true
)]
pub struct Cli {
    /// Memory of the VM, for example 512M or 8G
    #[arg(long, value_name = "SIZE", default_value = "2G")]
    pub memory: Memory,

    /// Number of CPUs of the VM [default: 4, or all if there are fewer]
    #[arg(long, value_name = "NUMBER", value_parser = clap::value_parser!(u32).range(1..))]
    pub cpus: Option<u32>,

    /// Make another folder available in the VM, at the same path. With :ro at the end, the VM can
    /// only read it
    #[arg(long, value_name = "FOLDER[:ro]")]
    add_dir: Vec<OsString>,

    /// Dev shell for the session: NAME, FOLDER or FOLDER#NAME of a flake, or none for the plain system
    /// [default: that of the project, if it has one]
    #[arg(long, value_name = "SHELL")]
    pub dev_shell: Option<Choice>,

    /// Prepare the dev shell again, for example if it depends on something that hotdesk cannot notice
    #[arg(long)]
    pub refresh_dev_shell: bool,

    // Everything from the first word on is kept as it is, including options and "--".
    #[command(subcommand)]
    start: Start,
}

#[derive(Debug, clap::Subcommand)]
enum Start {
    /// Show the caches of all projects and the space that they take
    #[command(hide = true)]
    Cache {
        #[command(subcommand)]
        action: Option<CacheAction>,
    },
    #[command(external_subcommand)]
    Name(Vec<OsString>),
}

#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum CacheAction {
    /// Delete the caches of a project. Sessions that still run keep their copies until they end
    Delete {
        /// A folder in the project [default: the current one]
        folder: Option<PathBuf>,
    },
}

/// What to do.
pub enum Task<'a> {
    /// Run this command in a VM.
    Run(Vec<OsString>),
    /// Look after the caches. Without an action, show them.
    Cache(Option<&'a CacheAction>),
}

impl Cli {
    pub fn added(&self) -> Vec<Added> {
        let added = |argument: &OsString| {
            let bytes = argument.as_bytes();
            let folder = bytes.strip_suffix(b":ro");
            Added {
                path: PathBuf::from(OsStr::from_bytes(folder.unwrap_or(bytes))),
                read_only: folder.is_some(),
            }
        };
        self.add_dir.iter().map(added).collect()
    }

    /// Whether an agent runs in the VM, and not only a shell.
    pub fn starts_agent(&self) -> bool {
        matches!(&self.start, Start::Name(words) if words.first().is_some_and(|name| name != "shell"))
    }

    pub fn task(&self) -> Result<Task<'_>> {
        let words = match &self.start {
            Start::Cache { action } => return Ok(Task::Cache(action.as_ref())),
            Start::Name(words) => words,
        };
        let (name, arguments) = words
            .split_first()
            .unwrap_or((const { &OsString::new() }, &[]));
        let program: &[&str] = match name.to_str() {
            Some("claude") => &["claude"],
            Some("shell") => &["bash", "--login"],
            _ => bail!(
                "there is no profile or command named '{}'. Available are: claude, shell, cache",
                name.display()
            ),
        };
        let program = program.iter().map(OsString::from);
        Ok(Task::Run(
            program.chain(arguments.iter().cloned()).collect(),
        ))
    }
}

/// Small, like the memory. Several VMs can use the same CPUs of the host.
pub fn default_cpus() -> u32 {
    let available = available_parallelism().map_or(1, NonZero::get);
    u32::try_from(available).unwrap_or(4).min(4)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory(NonZeroU64);

impl Memory {
    pub fn mib(self) -> u64 {
        self.0.get()
    }
}

impl FromStr for Memory {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let upper = text.to_ascii_uppercase();
        let (number, mib) = if let Some(number) = upper.strip_suffix('G') {
            (number, 1024)
        } else if let Some(number) = upper.strip_suffix('M') {
            (number, 1)
        } else {
            return Err("a number with M or G at the end is needed, for example 8G");
        };
        number
            .parse::<u64>()
            .ok()
            .and_then(|number| number.checked_mul(mib))
            .and_then(NonZeroU64::new)
            .map(Self)
            .ok_or("this is not a usable amount")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{CommandFactory, error::ErrorKind};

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
        assert_eq!(cli.memory.mib(), 8192);
        let Task::Run(command) = cli.task().unwrap() else {
            panic!("no program");
        };
        assert_eq!(command, ["claude", "--memory", "1G", "--", "--help", ""]);
    }

    #[test]
    fn caches_can_be_shown_and_deleted() {
        let action = |args: &[&str]| match parse(args).unwrap().task().unwrap() {
            Task::Cache(action) => action.cloned(),
            Task::Run(command) => panic!("{command:?}"),
        };
        assert_eq!(action(&["cache"]), None);
        let delete = |folder: Option<&str>| {
            let folder = folder.map(PathBuf::from);
            Some(CacheAction::Delete { folder })
        };
        assert_eq!(action(&["cache", "delete"]), delete(None));
        assert_eq!(action(&["cache", "delete", "/a b"]), delete(Some("/a b")));
        assert!(parse(&["cache", "remove"]).is_err());
        assert!(!parse(&["cache"]).unwrap().starts_agent());
    }

    #[test]
    fn folders_can_be_added() {
        let cli = parse(&["--add-dir", "a", "--add-dir", "/b:ro", "shell"]).unwrap();
        let added = |path: &str, read_only| Added {
            path: path.into(),
            read_only,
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
    fn unknown_names_are_errors() {
        for name in ["claud", "help", ""] {
            assert!(parse(&[name]).unwrap().task().is_err());
        }
        assert!(parse(&["--memory", "2G"]).is_err());
    }

    #[test]
    fn defaults() {
        let cli = parse(&["shell"]).unwrap();
        assert_eq!(cli.memory.mib(), 2048);
        assert!(cli.cpus.is_none());
        assert!((1..=4).contains(&default_cpus()));
    }

    #[test]
    fn sizes() {
        let mib = |text: &str| text.parse::<Memory>().map(Memory::mib);
        assert_eq!(mib("512M"), Ok(512));
        assert_eq!(mib("3g"), Ok(3072));
        for wrong in ["", "G", "0G", "2", "-1G", "1.5G", "99999999999999999999G"] {
            assert!(mib(wrong).is_err(), "{wrong}");
        }
        assert!(parse(&["--cpus", "0", "shell"]).is_err());
    }
}
