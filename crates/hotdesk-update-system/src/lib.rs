//! Installs Debian's security updates in the system for VMs.
//!
//! All later sessions use the result, so nothing that an agent did may get into it. Each update therefore starts from the
//! image that hotdesk brings, in a VM of its own that gets nothing of the user and only reaches Debian's servers. That VM
//! does not change its own system, but that on a second disk, so the result has nothing of a system that has run.
//! Before a session uses it, a VM starts with a copy.

use std::{
    ffi::OsString,
    fs::{self, File},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use hotdesk_disk::free_space;
use hotdesk_disk_mount::NEW;
use hotdesk_notice::{notice, size};
use hotdesk_rules::{Access, File as Copied, Mount, Plan, Rule};
use hotdesk_session::{Outcome, Preparation, Reach, Setup, Signals, Tools, prepare, try_out};
use hotdesk_system::{Cause, System, Systems, Updating};
use tracing::info;

/// Where the packages come from. The image names the same servers, see `nix/vm-image/build.sh`.
const SERVERS: [(&str, u16); 2] = [("deb.debian.org", 443), ("snapshot.debian.org", 443)];

/// How the VM recognises the disk with the new system
const SERIAL: &str = "hotdesk-new-system";

// Where the scripts expect everything
const NEW_SYSTEM: &str = "/run/hotdesk/new-system";
const INPUT: &str = "/run/hotdesk/update";
const SCRIPT: &str = "/run/hotdesk/update-system";
const PACKAGES: &str = "/run/hotdesk/packages";

const UPDATE: &str = include_str!("update.sh");
const FINISH: &str = include_str!("finish.sh");
const CHECK: &str = include_str!("check.sh");

/// The script's status if there is nothing new
const NOTHING_NEW: u8 = 3;

const MEMORY_MIB: u64 = 1024;
const CPUS: u32 = 2;

/// Much longer than an update takes with a slow connection. Nobody would notice one that hangs in the background.
const TIMEOUT: Duration = Duration::from_mins(60);

/// An update can need two copies of the system. The user needs the rest.
const NEEDED_SPACE: u64 = 5_000_000_000;

/// Everything that an update needs from the host
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Updater {
    /// Folder for everything that hotdesk stores
    pub cache: PathBuf,
    pub kernel: PathBuf,
    /// The image that hotdesk brings
    pub image: PathBuf,
    /// Folder with the programs of hotdesk. Without one, they are found through `PATH`.
    pub tools: Option<PathBuf>,
    /// Only for tests
    pub server: Option<Server>,
}

/// Stands in for Debian's servers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    /// `http://<address>:<port>`
    pub url: String,
    /// The file with the public key for its lists of packages
    pub key: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Updated {
    /// The current system already has everything that can be installed, or it was not time to look.
    Nothing,
    /// New sessions use a new system. These are the names of the packages that it has in another version than the one
    /// before. There are none if the server no longer has an update.
    Installed(Vec<String>),
    /// The user has rolled back the system in the meantime, so the update was thrown away.
    RolledBack,
    /// A signal has asked hotdesk to end.
    Stopped(i32),
}

impl Updater {
    /// For the program in the background, see [`Updater::from_arguments`]
    pub fn arguments(&self) -> Vec<OsString> {
        let mut arguments = vec![
            self.cache.clone().into(),
            self.kernel.clone().into(),
            self.image.clone().into(),
            self.tools.clone().unwrap_or_default().into(),
        ];
        if let Some(Server { url, key }) = &self.server {
            arguments.extend([url.into(), key.clone().into()]);
        }
        arguments
    }

    /// Nothing if these are not the arguments that hotdesk gives to the program.
    pub fn from_arguments(arguments: Vec<OsString>) -> Option<Self> {
        let mut arguments = arguments.into_iter();
        let mut next = || arguments.next();
        let updater = Self {
            cache: next()?.into(),
            kernel: next()?.into(),
            image: next()?.into(),
            tools: Some(next()?.into()).filter(|tools: &PathBuf| !tools.as_os_str().is_empty()),
            server: match next() {
                Some(url) => Some(Server {
                    url: url.into_string().ok()?,
                    key: next()?.into(),
                }),
                None => None,
            },
        };
        next().is_none().then_some(updater)
    }

    /// Looks for updates and installs them. Remembers an error, because nobody may see it.
    pub fn update(&self, cause: Cause, signals: &Signals) -> Result<Updated> {
        let stopped = || signals.stop().is_some();
        let systems = Systems::new(&self.cache, &self.image)?;
        let opened = systems.open()?;
        let waiting = || notice("waiting for another hotdesk, which updates the system of the VMs");
        let updating = match opened.lock(&waiting, &stopped) {
            Err(_) if stopped() => return Ok(Updated::Stopped(signals.stop().unwrap_or_default())),
            updating => updating?,
        };
        // Another one may have done it in the meantime.
        if cause == Cause::Daily && !systems.is_due()? {
            return Ok(Updated::Nothing);
        }
        updating.begin(cause)?;
        info!("looking for security updates for the system of the VMs");
        let result = self
            .install(&updating, systems.current()?.as_ref(), signals)
            // Messages have one line.
            .map_err(|error| anyhow!("{}", in_one_line(&format!("{error:#}"))));
        if let Some(signal) = signals.stop() {
            // Errors are only a consequence.
            return Ok(Updated::Stopped(signal));
        }
        match &result {
            Err(_) => {}
            Ok(Updated::Installed(names)) => {
                info!(
                    "new sessions use an updated system. Changed: {}",
                    names.join(", ")
                );
            }
            Ok(updated) => info!("the system stays as it is: {updated:?}"),
        }
        if let Err(error) = &result {
            updating.fail(&format!("{error:#}"))?;
        }
        result
    }

    fn install(
        &self,
        updating: &Updating,
        current: Option<&System>,
        signals: &Signals,
    ) -> Result<Updated> {
        let space = free_space(&self.cache)?;
        ensure!(
            space >= NEEDED_SPACE,
            "there is not enough free space for it in {}: it needs {} for a while",
            self.cache.display(),
            size(NEEDED_SPACE)
        );
        let work = fs::canonicalize(updating.work()?)?;
        let current = current.map_or(&[][..], |system| &system.packages);
        let input = self.input(&work, current)?;
        let shared = Rule::Mount(Mount {
            source: input,
            target: INPUT.into(),
            access: Access::ReadOnly,
        });
        let plan = Plan::new(vec![
            shared.clone(),
            Rule::File(Copied::new(SCRIPT, UPDATE)),
            Rule::Script(hotdesk_disk_mount::script(SERIAL, NEW_SYSTEM, NEW)),
        ])?;
        let backend = hotdesk_backend::new(|name| self.tool(name));
        let setup = self.setup(&backend, &plan)?;

        let (log, new) = (work.join("log"), work.join("new.img"));
        let packages = std::cell::RefCell::default();
        let outcome = prepare(
            &setup,
            &Preparation {
                serial: SERIAL,
                create: &|disk| setup.clone_image(disk, signals),
                result: PACKAGES,
                log: Some(&File::create_new(&log)?),
                finish: FINISH,
                keep: &|disk, result| {
                    fs::rename(disk, &new)?;
                    let result = String::from_utf8_lossy(result);
                    packages.replace(result.lines().map(str::to_owned).collect::<Vec<_>>());
                    Ok(())
                },
            },
            signals,
        )?;
        let log = fs::read(&log).unwrap_or_default();
        let log = String::from_utf8_lossy(&log);
        match outcome {
            Outcome::Exited(0) => {}
            Outcome::Exited(NOTHING_NEW) => {
                updating.confirm(held_back(&log))?;
                return Ok(Updated::Nothing);
            }
            Outcome::Exited(status) => bail!("{}", reason(&log, status)),
            Outcome::Stopped(signal) => return Ok(Updated::Stopped(signal)),
        }

        let plan = Plan::new(vec![shared])?;
        let trial = Setup {
            plan: &plan,
            system: Some(new.clone()),
            reach: Reach::Only(Vec::new()),
            ..setup
        };
        if let Outcome::Stopped(signal) =
            try_out(&trial, CHECK, signals).context("the updated system does not work")?
        {
            return Ok(Updated::Stopped(signal));
        }
        let packages = packages.into_inner();
        let names = new_names(&packages, current);
        Ok(if updating.save(&new, packages, held_back(&log))? {
            Updated::Installed(names)
        } else {
            Updated::RolledBack
        })
    }

    /// The only folder that the VM sees. VMs on a Mac need one, because without any, many connections end them.
    fn input(&self, work: &Path, current: &[String]) -> Result<PathBuf> {
        let folder = work.join("input");
        fs::create_dir(&folder)?;
        let lines = current.iter().flat_map(|name| [name, "\n"]);
        fs::write(folder.join("current"), lines.collect::<String>())?;
        if let Some(Server { key, .. }) = &self.server {
            fs::copy(key, folder.join("key"))
                .with_context(|| format!("cannot read {}", key.display()))?;
        }
        Ok(folder)
    }

    /// What both VMs have in common. They get nothing that belongs to the user.
    fn setup<'a>(
        &self,
        backend: &'a hotdesk_backend::Platform,
        plan: &'a Plan,
    ) -> Result<Setup<'a>> {
        let url = self.server.as_ref().map(|server| server.url.as_str());
        let servers = match url {
            Some(url) => vec![address(url).context("the server for tests has an unusual address")?],
            None => SERVERS.map(|(name, port)| (name.to_owned(), port)).into(),
        };
        let seconds = TIMEOUT.as_secs().to_string();
        // Whatever is still running at the end does not keep the disk.
        let command = [
            "sudo",
            "timeout",
            &seconds,
            "unshare",
            "--mount",
            "--pid",
            "--fork",
            "--kill-child",
            "--mount-proc",
            "bash",
            SCRIPT,
            url.unwrap_or_default(),
        ];
        Ok(Setup {
            newcomer: None,
            backend,
            tools: Tools {
                ssh: self.tool("ssh"),
                connect: self.tool("hotdesk-connect"),
                resize2fs: self.tool("resize2fs"),
                clipboard: None,
            },
            cache: self.cache.clone(),
            kernel: self.kernel.clone(),
            image: self.image.clone(),
            system: None,
            reach: Reach::Only(servers),
            cpus: CPUS,
            memory_mib: MEMORY_MIB,
            nested: false,
            translator: None,
            command: command.map(OsString::from).into(),
            current: PathBuf::new(),
            plan,
            shared_variables: Vec::new(),
            programs: Vec::new(),
            question: None,
            ports: Vec::new(),
            allowed: Vec::new(),
            delay: Duration::ZERO,
            editor: None,
            caches: None,
        })
    }

    fn tool(&self, name: &str) -> PathBuf {
        hotdesk_backend::tool(self.tools.as_deref(), name)
    }
}

fn address(url: &str) -> Option<(String, u16)> {
    let (host, port) = url.strip_prefix("http://")?.rsplit_once(':')?;
    Some((host.to_owned(), port.parse().ok()?))
}

/// The packages that the current system does not have in this version. The name of a file starts with that of its package.
fn new_names(packages: &[String], current: &[String]) -> Vec<String> {
    let new = packages.iter().filter(|package| !current.contains(package));
    new.filter_map(|package| Some(package.split_once('_')?.0.to_owned()))
        .collect()
}

/// The packages whose updates the script could not install
fn held_back(log: &str) -> Vec<String> {
    let names = log
        .lines()
        .find_map(|line| line.strip_prefix("hotdesk: held back:"));
    let names = names.unwrap_or_default().split_whitespace();
    names.map(str::to_owned).collect()
}

fn in_one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The first error of apt says the most. Others follow from it.
fn reason(log: &str, status: u8) -> String {
    let mut lines = log.lines().map(str::trim);
    let last = lines.clone().rfind(|line| !line.is_empty());
    lines
        .find_map(|line| line.strip_prefix("E: "))
        .or(last)
        .map_or_else(
            || format!("the update has ended with status {status}"),
            str::to_owned,
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn updater(server: Option<Server>, tools: Option<&str>) -> Updater {
        Updater {
            cache: "/cache".into(),
            kernel: "/kernel".into(),
            image: "/image".into(),
            tools: tools.map(PathBuf::from),
            server,
        }
    }

    fn server() -> Server {
        Server {
            url: "http://127.0.0.1:80".to_owned(),
            key: "/key".into(),
        }
    }

    #[test]
    fn arguments_arrive_unchanged() {
        for updater in [
            updater(None, None),
            updater(None, Some("/tools")),
            updater(Some(server()), Some("/tools")),
        ] {
            let arguments = updater.arguments();
            assert_eq!(Updater::from_arguments(arguments.clone()), Some(updater));
            for wrong in [
                [&arguments[..], &["".into(), "".into(), "".into()]].concat(),
                arguments.get(..3).unwrap().into(),
            ] {
                assert_eq!(Updater::from_arguments(wrong), None);
            }
        }
    }

    #[test]
    fn the_vm_only_gets_what_it_needs() {
        let plan = Plan::default();
        let backend = hotdesk_backend::new(|name| name.into());
        let real = updater(None, None);
        let setup = real.setup(&backend, &plan).unwrap();
        assert!(setup.newcomer.is_none() && setup.caches.is_none() && setup.editor.is_none());
        assert_eq!(setup.programs, []);
        let servers = SERVERS.map(|(name, port)| (name.to_owned(), port));
        assert_eq!(setup.reach, Reach::Only(servers.into()));
        assert_eq!(setup.command.last().unwrap(), "");
        let test = updater(Some(server()), None);
        let setup = test.setup(&backend, &plan).unwrap();
        assert_eq!(setup.reach, Reach::Only(vec![("127.0.0.1".to_owned(), 80)]));
        assert_eq!(setup.command.last().unwrap(), "http://127.0.0.1:80");
    }

    #[test]
    fn the_first_error_is_the_reason() {
        let log = "Get:1 a\nE: Failed to fetch a\nE: Some index files failed to download.\n";
        assert_eq!(reason(log, 1), "Failed to fetch a");
        assert_eq!(reason("one\ntwo\n\n", 1), "two");
        assert_eq!(reason("", 7), "the update has ended with status 7");
    }

    #[test]
    fn packages_that_are_held_back_are_found() {
        assert_eq!(
            held_back("Get:1 a\nhotdesk: held back: a b\nc\n"),
            ["a", "b"]
        );
        assert_eq!(held_back("Get:1 a\n"), [""; 0]);
    }

    #[test]
    fn an_error_has_one_line() {
        assert_eq!(in_one_line("it says:\n  one\n  two\n"), "it says: one two");
    }

    #[test]
    fn only_new_packages_are_mentioned() {
        let names = |list: &[&str]| list.iter().map(|&name| name.to_owned()).collect::<Vec<_>>();
        let current = names(&["a_1_all.deb", "b_1_arm64.deb"]);
        let new = names(&["a_1_all.deb", "b_2_arm64.deb", "c-d_1%3a2_arm64.deb"]);
        assert_eq!(new_names(&new, &current), ["b", "c-d"]);
    }
}
