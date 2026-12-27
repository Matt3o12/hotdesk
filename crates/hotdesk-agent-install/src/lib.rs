//! Keeps agents installed, and updates them in the background.
//!
//! A session never waits for an update: it gets the version that is there, and a program of its own looks for a newer
//! one. That program outlives the session, because many are shorter than a download.

use std::{
    ffi::OsString,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
};

use anyhow::{Context, Result};
use hotdesk_agents::Progress as Turn;
use hotdesk_agents::{Channel as Memory, Installed, Reason};
use hotdesk_download::Progress;
use hotdesk_release::{Channel, Releases, Version, Wanted};

#[derive(Debug, Clone)]
pub struct Installer<V> {
    /// The folder for the agents of all sources
    pub agents: PathBuf,
    pub vendor: V,
    pub mke2fs: PathBuf,
}

/// What is known without asking anybody
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    /// The version that a session would use
    pub installed: Option<String>,
    /// Why the last attempt to install something has failed
    pub error: Option<String>,
}

/// How the caller takes part in an installation
pub struct Listener<'a> {
    /// Called if another hotdesk installs something at the moment
    pub waiting: &'a dyn Fn(),
    /// Called before a download, with the number of its bytes if that is known
    pub started: &'a dyn Fn(&Version, Option<u64>),
    pub progress: Progress<'a>,
}

impl<V: Releases> Installer<V> {
    /// The disk with what the user wants, if it is there. For a channel, this can be an older version.
    pub fn find(&self, wanted: &Wanted) -> Result<Option<PathBuf>> {
        match self.known(wanted) {
            Some(version) => self.installed()?.find(&version, reason(wanted)),
            None => Ok(None),
        }
    }

    /// Installs what the user wants. For a channel, that is the newest version. Remembers why if that fails.
    pub fn install(&self, wanted: &Wanted, listener: &Listener) -> Result<PathBuf> {
        let installed = self.installed()?;
        let result = self.try_install(&installed, wanted, listener);
        // What the user has interrupted has not failed.
        if let Err(error) = &result
            && !(listener.progress.stopped)()
        {
            self.memory(wanted).fail(&format!("{error:#}"))?;
        }
        result
    }

    fn try_install(
        &self,
        installed: &Installed,
        wanted: &Wanted,
        listener: &Listener,
    ) -> Result<PathBuf> {
        let memory = self.memory(wanted);
        let version = match wanted {
            Wanted::Exact(version) => version,
            Wanted::Channel(channel) => &self.vendor.newest(*channel, listener.progress.stopped)?,
        };
        let turn = Turn {
            waiting: listener.waiting,
            stopped: listener.progress.stopped,
        };
        let disk = installed.find_or_create(version.as_str(), reason(wanted), &turn, |disk| {
            let started = |bytes| (listener.started)(version, bytes);
            self.vendor
                .create_disk(version, disk, &self.mke2fs, &started, listener.progress)
        })?;
        match wanted {
            Wanted::Exact(_) => memory.forget()?,
            Wanted::Channel(_) => memory.succeed(version.as_str())?,
        }
        Ok(disk)
    }

    /// What is known about the version that the user wants. Changes nothing.
    pub fn state(&self, wanted: &Wanted) -> Result<State> {
        let version = self.known(wanted);
        let installed = match version {
            Some(version) if Installed::has(&self.agents, self.vendor.source(), &version)? => {
                Some(version)
            }
            _ => None,
        };
        // An exact version needs nothing more once it is there, whoever has installed it.
        let is_done = installed.is_some() && matches!(wanted, Wanted::Exact(_));
        let error = self.memory(wanted).read().error;
        Ok(State {
            installed,
            error: error.filter(|_| !is_done),
        })
    }

    /// Does the work of [`Installer::update_in_background`]. Remembers an error, because nobody sees it.
    pub fn update(&self, channel: Channel) -> Result<()> {
        let wanted = Wanted::Channel(channel);
        let memory = self.memory(&wanted);
        // Another session may have started the same.
        self.installed()?.ensure_idle()?;
        if !memory.read().is_due() {
            return Ok(());
        }
        memory.begin()?;
        let listener = Listener {
            waiting: &|| {},
            started: &|_, _| {},
            progress: Progress {
                done: &|_| {},
                stopped: &|| false,
            },
        };
        self.install(&wanted, &listener).map(drop)
    }

    /// Looks for a new version if it is time for that, and installs it. Does not wait for the result. `helper` is a
    /// program that calls [`Installer::update`] with what [`from_arguments`] finds.
    pub fn update_in_background(&self, wanted: &Wanted, helper: &Path) -> Result<()> {
        self.background_update(wanted, helper)
            .map_or(Ok(()), run_in_background)
    }

    /// Nothing if it is not time for an update.
    fn background_update(&self, wanted: &Wanted, helper: &Path) -> Option<Command> {
        let Wanted::Channel(channel) = wanted else {
            return None;
        };
        if !self.memory(wanted).read().is_due() {
            return None;
        }
        let mut command = Command::new(helper);
        command.args(self.arguments(*channel));
        Some(command)
    }

    /// See [`from_arguments`].
    fn arguments(&self, channel: Channel) -> Vec<OsString> {
        let mut arguments = vec![
            self.vendor.source().into(),
            channel.name().into(),
            self.agents.clone().into(),
            self.mke2fs.clone().into(),
        ];
        arguments.extend(self.vendor.arguments());
        arguments
    }

    fn installed(&self) -> Result<Installed> {
        Installed::open(&self.agents, self.vendor.source())
    }

    fn memory(&self, wanted: &Wanted) -> Memory {
        let name = match wanted {
            Wanted::Exact(version) => version.as_str(),
            Wanted::Channel(channel) => channel.name(),
        };
        Memory::new(&self.agents, &format!("{}-{name}", self.vendor.source()))
    }

    /// The version that a session would use
    fn known(&self, wanted: &Wanted) -> Option<String> {
        match wanted {
            Wanted::Exact(version) => Some(version.to_string()),
            Wanted::Channel(_) => self.memory(wanted).read().version,
        }
    }
}

/// What the program in the background has to do. `vendor` finds the vendor by the name of its source, and gets the rest
/// of the arguments. Nothing if these are not the arguments that hotdesk gives to the program.
pub fn from_arguments<V: Releases>(
    arguments: Vec<OsString>,
    vendor: impl FnOnce(&str, Vec<OsString>) -> Option<V>,
) -> Option<(Installer<V>, Channel)> {
    let mut arguments = arguments.into_iter();
    let source = arguments.next()?;
    let channel = Channel::parse(arguments.next()?.to_str()?)?;
    let (agents, mke2fs) = (arguments.next()?.into(), arguments.next()?.into());
    let installer = Installer {
        agents,
        mke2fs,
        vendor: vendor(source.to_str()?, arguments.collect())?,
    };
    Some((installer, channel))
}

/// Starts a program that has nothing to do with the terminal, and goes on after the session.
fn run_in_background(mut command: Command) -> Result<()> {
    let mut child = command
        .current_dir("/")
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("cannot run {}", command.get_program().display()))?;
    // Only for a session that takes longer. Nobody waits for this thread.
    thread::spawn(move || child.wait());
    Ok(())
}

fn reason(wanted: &Wanted) -> Reason {
    match wanted {
        Wanted::Exact(_) => Reason::Chosen,
        Wanted::Channel(_) => Reason::Newest,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, fs};

    use anyhow::ensure;
    use tempfile::TempDir;

    /// Stands in for the vendor. All exact versions exist.
    struct Fake {
        latest: Cell<Result<&'static str, &'static str>>,
        is_offline: Cell<bool>,
        requests: Cell<usize>,
        agents: PathBuf,
        /// Whether other sessions would have started an update during the last question for the newest version
        was_due: Cell<bool>,
    }

    impl Fake {
        fn answer(&self) -> Result<()> {
            self.requests.set(self.requests.get() + 1);
            ensure!(!self.is_offline.get(), "no internet");
            Ok(())
        }
    }

    impl Releases for Fake {
        fn source(&self) -> &'static str {
            "claude"
        }

        fn arguments(&self) -> Vec<OsString> {
            vec!["https://site".into(), "/curl".into()]
        }

        fn newest(&self, _: Channel, _: &dyn Fn() -> bool) -> Result<Version> {
            let memory = Memory::new(&self.agents, "claude-latest");
            self.was_due.set(memory.read().is_due());
            self.answer()?;
            let version = self.latest.get().map_err(anyhow::Error::msg)?;
            Ok(Version::parse(version).unwrap())
        }

        fn create_disk(
            &self,
            version: &Version,
            target: &Path,
            _: &Path,
            started: &dyn Fn(Option<u64>),
            _: Progress,
        ) -> Result<()> {
            self.answer()?;
            started(Some(7));
            Ok(fs::write(target, version.as_str())?)
        }
    }

    struct Setup {
        _folder: TempDir,
        installer: Installer<Fake>,
    }

    impl Setup {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let agents = folder.path().join("agents");
            let installer = Installer {
                agents: agents.clone(),
                mke2fs: "/missing/mke2fs".into(),
                vendor: Fake {
                    agents,
                    was_due: Cell::new(false),
                    latest: Cell::new(Ok("1.0.0")),
                    is_offline: Cell::new(false),
                    requests: Cell::new(0),
                },
            };
            Self {
                _folder: folder,
                installer,
            }
        }

        fn install(&self, wanted: &str) -> Result<PathBuf> {
            self.install_unless(false, wanted)
        }

        fn install_unless(&self, is_stopped: bool, wanted: &str) -> Result<PathBuf> {
            let listener = Listener {
                waiting: &|| {},
                started: &|_, _| {},
                progress: Progress {
                    done: &|_| {},
                    stopped: &|| is_stopped,
                },
            };
            self.installer.install(&want(wanted), &listener)
        }

        /// How often the vendor was asked for something since the last time
        fn requests(&self) -> usize {
            self.installer.vendor.requests.take()
        }

        fn publish(&self, latest: Result<&'static str, &'static str>) {
            self.installer.vendor.latest.set(latest);
        }

        fn go_offline(&self, is_offline: bool) {
            self.installer.vendor.is_offline.set(is_offline);
        }
    }

    /// As if enough time has passed since the last update
    fn make_due(agents: &Path) {
        let file = agents.join("claude-latest");
        let text = fs::read_to_string(&file).unwrap();
        let (_, rest) = text.split_once('\n').unwrap();
        fs::write(file, format!("1\n{rest}")).unwrap();
    }

    fn want(text: &str) -> Wanted {
        Wanted::parse(text).unwrap()
    }

    #[test]
    fn an_exact_version_is_only_fetched_once() {
        let setup = Setup::new();
        let installer = &setup.installer;
        assert_eq!(installer.find(&want("1.0.0")).unwrap(), None);
        let disk = setup.install("1.0.0").unwrap();
        assert_eq!(fs::read(&disk).unwrap(), b"1.0.0");
        // Nobody asks which version is the newest.
        assert_eq!(setup.requests(), 1);
        setup.go_offline(true);
        assert_eq!(setup.install("1.0.0").unwrap(), disk);
        assert_eq!(installer.find(&want("1.0.0")).unwrap(), Some(disk));
        assert_eq!(setup.requests(), 0);
        let state = installer.state(&want("1.0.0")).unwrap();
        assert_eq!(state.installed.as_deref(), Some("1.0.0"));
        assert_eq!(state.error, None);
        let error = setup.install("1.0.1").unwrap_err();
        assert!(format!("{error:#}").contains("no internet"), "{error:#}");
        assert_eq!(installer.find(&want("1.0.1")).unwrap(), None);
        let state = installer.state(&want("1.0.1")).unwrap();
        assert_eq!(state.installed, None);
        assert_eq!(state.error, Some(format!("{error:#}")));

        // A channel can bring the same version.
        setup.go_offline(false);
        setup.publish(Ok("1.0.1"));
        setup.install("latest").unwrap();
        let state = installer.state(&want("1.0.1")).unwrap();
        assert_eq!(
            (state.installed.as_deref(), state.error),
            (Some("1.0.1"), None)
        );
    }

    #[test]
    fn a_channel_is_updated_once_a_day() {
        let setup = Setup::new();
        let installer = &setup.installer;
        let latest = want("latest");
        let first = setup.install("latest").unwrap();
        assert_eq!(installer.find(&latest).unwrap(), Some(first.clone()));

        setup.publish(Ok("1.0.1"));
        setup.requests();
        installer.update(Channel::Latest).unwrap();
        assert_eq!(setup.requests(), 0);
        make_due(&installer.agents);
        installer.update(Channel::Latest).unwrap();
        // Even if this one had never come to an end
        assert!(!installer.vendor.was_due.get());
        let second = installer.find(&latest).unwrap().unwrap();
        assert_ne!(second, first);
        // Sessions with the exact version still have it.
        assert_eq!(installer.find(&want("1.0.0")).unwrap(), Some(first));

        setup.publish(Err("no version"));
        make_due(&installer.agents);
        installer.update(Channel::Latest).unwrap_err();
        setup.requests();
        // A failure changes nothing, and is not tried again immediately.
        installer.update(Channel::Latest).unwrap();
        assert_eq!(setup.requests(), 0);
        assert_eq!(installer.find(&latest).unwrap(), Some(second));
        let checked = installer.state(&latest).unwrap();
        assert_eq!(checked.installed.as_deref(), Some("1.0.1"));
        assert_eq!(checked.error.as_deref(), Some("no version"));
    }

    #[test]
    fn what_the_user_interrupts_has_not_failed() {
        let setup = Setup::new();
        setup.go_offline(true);
        for wanted in ["1.0.0", "latest"] {
            for (is_stopped, is_remembered) in [(true, false), (false, true)] {
                setup.install_unless(is_stopped, wanted).unwrap_err();
                let state = setup.installer.state(&want(wanted)).unwrap();
                assert_eq!(state.error.is_some(), is_remembered);
            }
        }
    }

    #[test]
    fn the_program_gets_everything_it_needs() {
        let setup = Setup::new();
        let installer = &setup.installer;
        for channel in [Channel::Latest, Channel::Stable] {
            let arguments = installer.arguments(channel);
            let (found, same) = from_arguments(arguments, |source, rest| {
                assert_eq!(source, "claude");
                assert_eq!(rest, installer.vendor.arguments());
                Some(Setup::new().installer.vendor)
            })
            .unwrap();
            assert_eq!(same, channel);
            assert_eq!(found.agents, installer.agents);
            assert_eq!(found.mke2fs, installer.mke2fs);
        }
        for wrong in [
            &["claude", "latest"] as &[&str],
            &["claude", "1.0.0", "a", "b"],
        ] {
            let wrong = wrong.iter().map(Into::into).collect();
            assert!(from_arguments(wrong, |_, _| None::<Fake>).is_none());
        }
    }

    #[test]
    fn a_session_only_starts_an_update_if_it_is_time_for_that() {
        let setup = Setup::new();
        let installer = &setup.installer;
        let command = |wanted| installer.background_update(&want(wanted), Path::new("/helper"));
        assert!(command("1.0.0").is_none());
        // Nothing is known about it yet.
        assert!(command("latest").is_some());
        setup.install("latest").unwrap();
        assert!(command("latest").is_none());
        make_due(&installer.agents);
        let command = command("latest").unwrap();
        assert_eq!(command.get_program(), "/helper");
        let arguments = installer.arguments(Channel::Latest);
        assert!(command.get_args().eq(&arguments));
    }
}

/// Runs a real program, because this is about processes. Needs `sh` and `sleep`.
#[cfg(test)]
mod integration {
    use super::*;
    use std::{fs, thread::sleep, time::Duration};

    #[test]
    fn nobody_waits_for_a_program_in_the_background() {
        let folder = tempfile::tempdir().unwrap();
        let (go_on, done) = (folder.path().join("go-on"), folder.path().join("done"));
        let script = r#"until [ -e "$1" ]; do [ -d "$2" ] || exit; sleep 0.01; done; : > "$3""#;
        let mut command = Command::new("sh");
        command
            .args(["-c", script, "sh"])
            .args([&go_on, folder.path(), &done]);
        // It only ends after this has returned.
        run_in_background(command).unwrap();
        assert!(!done.exists());
        fs::write(go_on, "").unwrap();
        for _ in 0..1000 {
            if done.exists() {
                return;
            }
            sleep(Duration::from_millis(10));
        }
        panic!("the program did not run");
    }
}
