//! Keeps Claude installed, and updates it in the background.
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
use hotdesk_agents::{Channel as Memory, Installed, Reason};
use hotdesk_claude_release::Channel;

pub use hotdesk_agents::Progress as Turn;
pub use hotdesk_claude_release::{SERVER, Vendor, Version, Wanted};
pub use hotdesk_download::{Programs, Progress};

/// Keeps these apart from agents that come from somewhere else.
const SOURCE: &str = "claude";

#[derive(Debug, Clone)]
pub struct Installer {
    /// The folder for the agents of all sources
    pub agents: PathBuf,
    pub vendor: Vendor,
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
    /// Called before a download, with the number of its bytes
    pub started: &'a dyn Fn(&Version, u64),
    pub progress: Progress<'a>,
}

impl Installer {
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
            Some(version) if Installed::has(&self.agents, SOURCE, &version)? => Some(version),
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

    /// Looks for a new version if it is time for that, and installs it. Does not wait for the result. `helper` is the
    /// program of this crate.
    pub fn update_in_background(&self, wanted: &Wanted, helper: &Path) -> Result<()> {
        let Wanted::Channel(channel) = wanted else {
            return Ok(());
        };
        if !self.memory(wanted).read().is_due() {
            return Ok(());
        }
        let mut child = Command::new(helper)
            .args(self.arguments(*channel))
            .current_dir("/")
            // It has nothing to do with the terminal, and goes on after the session.
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("cannot run {}", helper.display()))?;
        // Only for a session that takes longer. Nobody waits for this thread.
        thread::spawn(move || child.wait());
        Ok(())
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

    /// For the program of this crate, see [`Installer::from_arguments`].
    fn arguments(&self, channel: Channel) -> [OsString; 8] {
        let Vendor {
            server,
            key,
            programs,
            sqv,
        } = &self.vendor;
        [
            channel.name().into(),
            self.agents.clone().into(),
            self.mke2fs.clone().into(),
            server.into(),
            key.clone().unwrap_or_default().into(),
            programs.curl.clone().into(),
            programs.zstd.clone().into(),
            sqv.clone().into(),
        ]
    }

    /// Nothing if these are not the arguments that hotdesk gives to the program.
    pub fn from_arguments(arguments: Vec<OsString>) -> Option<(Self, Channel)> {
        let [channel, agents, mke2fs, server, key, curl, zstd, sqv] =
            <[_; 8]>::try_from(arguments).ok()?;
        let Ok(Wanted::Channel(channel)) = Wanted::parse(channel.to_str()?) else {
            return None;
        };
        let installer = Self {
            agents: agents.into(),
            mke2fs: mke2fs.into(),
            vendor: Vendor {
                server: server.into_string().ok()?,
                key: Some(key.into()).filter(|key: &PathBuf| !key.as_os_str().is_empty()),
                programs: Programs {
                    curl: curl.into(),
                    zstd: zstd.into(),
                },
                sqv: sqv.into(),
            },
        };
        Some((installer, channel))
    }

    fn installed(&self) -> Result<Installed> {
        Installed::open(&self.agents, SOURCE)
    }

    fn memory(&self, wanted: &Wanted) -> Memory {
        let name = match wanted {
            Wanted::Exact(version) => version.as_str(),
            Wanted::Channel(channel) => channel.name(),
        };
        Memory::new(&self.agents, &format!("{SOURCE}-{name}"))
    }

    /// The version that a session would use
    fn known(&self, wanted: &Wanted) -> Option<String> {
        match wanted {
            Wanted::Exact(version) => Some(version.to_string()),
            Wanted::Channel(_) => self.memory(wanted).read().version,
        }
    }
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
    use std::{fs, os::unix::fs::PermissionsExt, thread::sleep, time::Duration};

    use tempfile::TempDir;

    /// A server with small programs. Scripts stand in for the programs that hotdesk needs, because none of them can be
    /// expected where this is built.
    struct Site {
        folder: TempDir,
        installer: Installer,
    }

    impl Site {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path();
            let script = |name: &str, text: &str| {
                let file = path.join(name);
                fs::write(&file, format!("#!/bin/sh\nset -e\n{text}\n")).unwrap();
                fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
                file
            };
            // The address is the last argument.
            let curl = script(
                "curl",
                &format!(
                    r#"for url; do :; done
                    echo "$url" >> {0}/log
                    [ ! -e {0}/offline ] || {{ echo "curl: (6) no internet" >&2; exit 6; }}
                    file={0}/site/${{url#https://site/}}
                    [ -e "$file" ] || {{ echo "curl: (22) The requested URL returned error: 404" >&2; exit 22; }}
                    cat "$file""#,
                    path.display()
                ),
            );
            let installer = Installer {
                agents: path.join("agents"),
                mke2fs: "mke2fs".into(),
                vendor: Vendor {
                    server: "https://site".into(),
                    key: None,
                    programs: Programs {
                        curl,
                        zstd: script("zstd", r#"for file; do :; done; cat "$file""#),
                    },
                    // A signature is a copy of what it belongs to.
                    sqv: script("sqv", r#"cmp "$4" "$5""#),
                },
            };
            Self { folder, installer }
        }

        fn write(&self, name: &str, content: &str) {
            let file = self.folder.path().join("site").join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }

        fn publish(&self, version: &str) {
            let binary =
                format!(r#"{{"binary": "claude.zst", "size": 7, "checksum": "{CHECKSUM}"}}"#);
            let manifest = format!(
                r#"{{"version": "{version}", "platforms": {{"linux-arm64": {binary}, "linux-x64": {binary}}}}}"#
            );
            self.write(&format!("{version}/manifest.zst.json"), &manifest);
            self.write(&format!("{version}/manifest.zst.json.sig"), &manifest);
            for platform in ["linux-arm64", "linux-x64"] {
                self.write(&format!("{version}/{platform}/claude.zst"), "program");
            }
        }

        fn install(&self, wanted: &str) -> Result<PathBuf> {
            let listener = Listener {
                waiting: &|| {},
                started: &|_, _| {},
                progress: Progress {
                    done: &|_| {},
                    stopped: &|| false,
                },
            };
            self.installer.install(&want(wanted), &listener)
        }

        /// How often something was asked for since the last time
        fn requests(&self) -> usize {
            let log = self.folder.path().join("log");
            let count = fs::read_to_string(&log).unwrap_or_default().lines().count();
            let _ = fs::remove_file(log);
            count
        }

        fn go_offline(&self) {
            fs::write(self.folder.path().join("offline"), "").unwrap();
        }

        /// As if this much time has passed
        fn make_due(&self) {
            let file = self.installer.agents.join("claude-latest");
            let text = fs::read_to_string(&file).unwrap();
            let (_, rest) = text.split_once('\n').unwrap();
            fs::write(file, format!("1\n{rest}")).unwrap();
        }
    }

    /// SHA-256 of "program"
    const CHECKSUM: &str = "1310ca2c8932dbd118668bd97442558a3e1f546b5e15c69699dfbd6024f548d8";

    fn want(text: &str) -> Wanted {
        Wanted::parse(text).unwrap()
    }

    #[test]
    fn the_folder_is_the_same() {
        assert_eq!(hotdesk_agents::FOLDER, hotdesk_claude_release::FOLDER);
    }

    #[test]
    fn an_exact_version_is_only_fetched_once() {
        let site = Site::new();
        site.publish("1.0.0");
        assert_eq!(site.installer.find(&want("1.0.0")).unwrap(), None);
        let disk = site.install("1.0.0").unwrap();
        assert!(site.requests() > 0);
        site.go_offline();
        assert_eq!(site.install("1.0.0").unwrap(), disk);
        assert_eq!(site.installer.find(&want("1.0.0")).unwrap(), Some(disk));
        assert_eq!(site.requests(), 0);
        let state = site.installer.state(&want("1.0.0")).unwrap();
        assert_eq!(state.installed.as_deref(), Some("1.0.0"));
        assert_eq!(state.error, None);
        let error = site.install("1.0.1").unwrap_err();
        assert!(format!("{error:#}").contains("no internet"), "{error:#}");
        let state = site.installer.state(&want("1.0.1")).unwrap();
        assert_eq!(state.installed, None);
        assert_eq!(state.error, Some(format!("{error:#}")));

        // A channel can bring the same version.
        fs::remove_file(site.folder.path().join("offline")).unwrap();
        site.publish("1.0.1");
        site.write("latest", "1.0.1");
        site.install("latest").unwrap();
        let state = site.installer.state(&want("1.0.1")).unwrap();
        assert_eq!(
            (state.installed.as_deref(), state.error),
            (Some("1.0.1"), None)
        );
    }

    #[test]
    fn nothing_that_is_wrong_is_installed() {
        let (manifest, program) = ("1.0.0/manifest.zst.json", "claude.zst");
        for (what, message) in [
            ("signature", "valid signature"),
            ("other version", "description of version 1.0.1"),
            ("checksum", "is damaged"),
            ("too long", "claude.zst: it is larger than expected"),
            ("missing", "does not exist"),
        ] {
            let site = Site::new();
            site.publish("1.0.0");
            site.publish("1.0.1");
            let programs = |content| {
                for platform in ["linux-arm64", "linux-x64"] {
                    site.write(&format!("1.0.0/{platform}/{program}"), content);
                }
            };
            match what {
                "signature" => site.write(&format!("{manifest}.sig"), "x"),
                "other version" => {
                    let other = site.folder.path().join("site/1.0.1/manifest.zst.json");
                    let other = fs::read_to_string(other).unwrap();
                    site.write(manifest, &other);
                    site.write(&format!("{manifest}.sig"), &other);
                }
                "checksum" => programs("Program"),
                "too long" => programs("program and more"),
                _ => fs::remove_dir_all(site.folder.path().join("site/1.0.0")).unwrap(),
            }
            let error = format!("{:#}", site.install("1.0.0").unwrap_err());
            assert!(error.contains(message), "{what}: {error}");
            assert_eq!(site.installer.find(&want("1.0.0")).unwrap(), None);
        }
    }

    #[test]
    fn a_channel_is_updated_once_a_day() {
        let site = Site::new();
        let latest = want("latest");
        let Wanted::Channel(channel) = latest else {
            unreachable!()
        };
        site.publish("1.0.0");
        site.publish("1.0.1");
        site.write("latest", "1.0.0\n");
        let first = site.install("latest").unwrap();
        assert_eq!(site.installer.find(&latest).unwrap(), Some(first.clone()));

        site.write("latest", "1.0.1");
        site.requests();
        site.installer.update(channel).unwrap();
        assert_eq!(site.requests(), 0);
        site.make_due();
        site.installer.update(channel).unwrap();
        let second = site.installer.find(&latest).unwrap().unwrap();
        assert_ne!(second, first);
        // Sessions with the exact version still have it.
        assert_eq!(site.installer.find(&want("1.0.0")).unwrap(), Some(first));

        site.write("latest", "../../1.0.0");
        site.make_due();
        site.installer.update(channel).unwrap_err();
        site.requests();
        // A failure changes nothing, and is not tried again immediately.
        site.installer.update(channel).unwrap();
        assert_eq!(site.requests(), 0);
        assert_eq!(site.installer.find(&latest).unwrap(), Some(second));
        let checked = site.installer.state(&latest).unwrap();
        assert_eq!(checked.installed.as_deref(), Some("1.0.1"));
        assert!(
            checked
                .error
                .unwrap()
                .contains("does not contain a version")
        );
    }

    #[test]
    fn the_program_gets_everything_it_needs() {
        let mut site = Site::new();
        for key in [None, Some(PathBuf::from("/key"))] {
            site.installer.vendor.key = key;
            for channel in [Channel::Latest, Channel::Stable] {
                let arguments = site.installer.arguments(channel);
                let (found, same) = Installer::from_arguments(arguments.into()).unwrap();
                assert_eq!(same, channel);
                assert_eq!(format!("{found:?}"), format!("{:?}", site.installer));
            }
        }
        assert!(Installer::from_arguments(vec!["latest".into()]).is_none());
    }

    #[test]
    fn a_session_does_not_wait_for_the_update() {
        let site = Site::new();
        let helper = site.folder.path().join("helper");
        let result = site.folder.path().join("result");
        let script = format!("#!/bin/sh\nsleep 1\necho \"$1\" > {}\n", result.display());
        fs::write(&helper, script).unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
        site.installer
            .update_in_background(&want("1.0.0"), &helper)
            .unwrap();
        site.installer
            .update_in_background(&want("stable"), &helper)
            .unwrap();
        assert!(!result.exists());
        for _ in 0..100 {
            if fs::read_to_string(&result).is_ok_and(|text| text == "stable\n") {
                return;
            }
            sleep(Duration::from_millis(100));
        }
        panic!("the program did not run");
    }
}
