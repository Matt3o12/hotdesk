//! Applies rules in a VM.
//!
//! Everything happens in one step, because each login costs time.

use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStringExt,
    path::Path,
};

use hotdesk_rules::{Access, HOME, Plan, USER};
use hotdesk_ssh::quote;

/// The name of a mount for the VM and the platform. It depends on the position in the plan.
pub fn tag(position: usize) -> String {
    format!("share-{position}")
}

/// Exists in the VM once it is ready, and belongs to root.
const SCRIPT: &str = "/run/hotdesk/setup";

/// Exists in the VM once programs can use the network. Usually, this is the case before the setup is
/// done.
const NETWORK: &str = "/run/hotdesk/network";

/// Creates that file.
const TUNNEL: &str = "hotdesk-tunnel.service";

/// Holds the files that cover others.
const COVERS: &str = "/etc/hotdesk/covers";

/// `mkdir` gets this many folders at once. All arguments together must not be too long.
const FOLDERS_AT_ONCE: usize = 500;

/// A command for the VM's root, and what it reads from its standard input.
#[derive(Debug)]
pub struct Setup {
    pub command: OsString,
    pub input: Vec<u8>,
}

/// Writes the files and mounts the folders, and waits for the network. Variables are not part of it.
///
/// The script is a part of the input, because its length is not limited there.
pub fn setup(plan: &Plan) -> Setup {
    let (script, contents) = script(plan);
    let length = script.len();
    Setup {
        command: format!(
            "head -c {length} > {SCRIPT} && sh {SCRIPT} && {}",
            wait_for_network(NETWORK)
        )
        .into(),
        input: [script.into_vec(), contents].concat(),
    }
}

/// A command that returns once this file exists. It fails with a message if that will not happen.
///
/// The service is started again a few times, and only counts as failed after the last one. Asking for
/// that takes longer than usually the whole wait, so it is rare.
fn wait_for_network(file: &str) -> String {
    format!(
        "{{ n=0; until [ -e {file} ]; do \
         n=$((n + 1)); \
         if [ $((n % 40)) = 0 ] && systemctl -q is-failed {TUNNEL}; then \
         echo \"the network does not start: $(journalctl -q -b -u {TUNNEL} -t tunnel -o cat -n 1)\" >&2; \
         exit 1; fi; \
         sleep 0.005; done; }}"
    )
}

/// The script, and the contents of all files one after the other.
fn script(plan: &Plan) -> (OsString, Vec<u8>) {
    // Inside another shared folder, this would create it on the host.
    let is_inside = |target: &Path| {
        plan.mounts
            .iter()
            .any(|outer| outer.target != target && target.starts_with(&outer.target))
    };
    let targets = plan.mounts.iter().map(|mount| mount.target.as_path());
    let folders = plan
        .files
        .iter()
        .filter_map(|file| file.target.parent())
        .chain(plan.links.iter().filter_map(|link| link.path.parent()))
        .chain(targets.filter(|target| !is_inside(target)))
        .chain((!plan.covers.is_empty()).then_some(Path::new(COVERS)));

    let mut script = Script("set -eu; umask 022\n".into());
    script.create(folders);
    let mut contents = Vec::new();
    let covers: Vec<_> = (0..plan.covers.len())
        .map(|position| Path::new(COVERS).join(position.to_string()))
        .collect();
    let covering = plan.covers.iter().zip(&covers);
    let files = plan.files.iter().map(|file| (file, &file.target));
    for (file, target) in files.chain(covering.clone()) {
        // As everything in a shared folder does
        let belongs_to_user = file.target.starts_with(HOME) || target.starts_with(COVERS);
        let target = target.as_os_str();
        // There can be many empty files, and this does not start a program.
        let source = match file.content.len() {
            0 => ":".to_owned(),
            length => format!("head -c {length}"),
        };
        script.0.push(format!("{source} > "));
        script.line(&[target]);
        if file.executable {
            script.0.push("chmod +x ");
            script.line(&[target]);
        }
        if belongs_to_user {
            script.0.push(format!("chown {USER}: "));
            script.line(&[target]);
        }
        contents.extend(&file.content);
    }
    for link in &plan.links {
        let path = link.path.as_os_str();
        // The VM may have something of its own there.
        for test in ["[ -e ", "[ -L "] {
            script.0.push(test);
            script.0.push(quote(path));
            script.0.push(" ] || ");
        }
        script.0.push("ln -s -- ");
        script.line(&[link.destination.as_os_str(), path]);
    }
    for (position, mount) in plan.mounts.iter().enumerate() {
        // The host decides about the access. This only makes the VM say so in advance.
        let access = match mount.access {
            Access::Writable => "rw",
            Access::ReadOnly | Access::Readable | Access::Optional { .. } => "ro",
        };
        let tag = tag(position);
        script
            .0
            .push(format!("mount -t virtiofs -o {access} {tag} "));
        script.line(&[mount.target.as_os_str()]);
    }
    for (file, cover) in covering {
        script.0.push("mount --bind -- ");
        script.line(&[cover.as_os_str(), file.target.as_os_str()]);
    }
    (script.0, contents)
}

/// A script that returns once everything the VM has written to shared folders is on the host.
/// Only what programs write through mapped memory would be missing otherwise.
///
/// The VM's own disk is left out. It is about to be deleted, and could take long.
pub fn flush(plan: &Plan) -> OsString {
    let mut script = Script("exec sync -f -- ".into());
    let targets: Vec<_> = plan
        .mounts
        .iter()
        .filter(|mount| mount.access == Access::Writable)
        .map(|mount| mount.target.as_os_str())
        .collect();
    script.line(&targets);
    script.0
}

struct Script(OsString);

impl Script {
    /// Adds words and ends the line.
    fn line(&mut self, words: &[&OsStr]) {
        for word in words {
            self.0.push(quote(word));
            self.0.push(" ");
        }
        self.0.push("\n");
    }

    /// Creates folders with their parents. Those in the home folder belong to the user.
    fn create<'a>(&mut self, folders: impl Iterator<Item = &'a Path>) {
        let (in_home, others): (BTreeSet<_>, BTreeSet<_>) =
            folders.partition(|folder| folder.starts_with(HOME));
        let others: Vec<_> = others.into_iter().map(Path::as_os_str).collect();
        for folders in others.chunks(FOLDERS_AT_ONCE) {
            self.0.push("mkdir -p -- ");
            self.line(folders);
        }
        // Each parent has to be named, because the owner is only set for these. In this order,
        // they come first.
        let in_home: BTreeSet<_> = in_home
            .into_iter()
            .flat_map(Path::ancestors)
            .filter(|folder| folder.starts_with(HOME) && *folder != Path::new(HOME))
            .collect();
        if !in_home.is_empty() {
            self.0.push(format!("install -d -o {USER} -g {USER} -- "));
            let folders: Vec<_> = in_home.into_iter().map(Path::as_os_str).collect();
            self.line(&folders);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_rules::{File, Link, Mount};
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};

    fn lines(plan: &Plan) -> Vec<String> {
        let script = script(plan).0.into_string().unwrap();
        script.lines().skip(1).map(str::to_owned).collect()
    }

    #[test]
    fn folders_are_only_created_outside_of_shared_ones() {
        let plan = Plan {
            mounts: vec![
                Mount::same_path(Path::new("/it's"), Access::ReadOnly),
                Mount::same_path(Path::new("/it's/in"), Access::Writable),
            ],
            ..Plan::default()
        };
        assert_eq!(
            lines(&plan),
            [
                r"mkdir -p -- '/it'\''s' ",
                r"mount -t virtiofs -o ro share-0 '/it'\''s' ",
                r"mount -t virtiofs -o rw share-1 '/it'\''s/in' ",
            ]
        );
        assert_eq!(flush(&plan), "exec sync -f -- '/it'\\''s/in' \n");
    }

    #[test]
    fn everything_in_the_home_folder_belongs_to_the_user() {
        let plan = Plan {
            files: vec![File::new("/home/agent/.a/b/file", "four")],
            ..Plan::default()
        };
        assert_eq!(
            lines(&plan),
            [
                "install -d -o agent -g agent -- '/home/agent/.a' '/home/agent/.a/b' ",
                "head -c 4 > '/home/agent/.a/b/file' ",
                "chown agent: '/home/agent/.a/b/file' ",
            ]
        );
    }

    #[test]
    fn covers_come_after_the_folders() {
        let plan = Plan {
            mounts: vec![Mount::same_path(Path::new("/a"), Access::Writable)],
            covers: vec![File::new("/a/file", "four")],
            ..Plan::default()
        };
        assert_eq!(
            lines(&plan),
            [
                "mkdir -p -- '/a' '/etc/hotdesk/covers' ",
                "head -c 4 > '/etc/hotdesk/covers/0' ",
                "chown agent: '/etc/hotdesk/covers/0' ",
                "mount -t virtiofs -o rw share-0 '/a' ",
                "mount --bind -- '/etc/hotdesk/covers/0' '/a/file' ",
            ]
        );
    }

    #[test]
    fn a_network_that_does_not_start_ends_the_wait() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("network");
        let wait = wait_for_network(file.to_str().unwrap());
        let run = |systemctl: &str| {
            let script =
                format!("systemctl() {{ {systemctl}; }}; journalctl() {{ echo reason; }}; {wait}");
            let output = Command::new("sh").arg("-c").arg(script).output().unwrap();
            let message = String::from_utf8(output.stderr).unwrap();
            (output.status.code(), message)
        };
        let message = "the network does not start: reason\n".to_owned();
        assert_eq!(run("true"), (Some(1), message));
        // It is started again, and works then.
        let later = format!(": > '{}'; false", file.display());
        assert_eq!(run(&later), (Some(0), String::new()));
        assert_eq!(run("exit 9"), (Some(0), String::new()));
    }

    #[test]
    fn files_and_links_are_created() {
        let folder = tempfile::tempdir().unwrap();
        let contents: [&[u8]; 3] = [b"no line break", b"", b"\0\xff\n\n"];
        let files = contents.iter().enumerate().map(|(number, content)| File {
            executable: number == 2,
            ..File::new(folder.path().join(format!("new/{number}")), *content)
        });
        // The second path is taken.
        let links = ["link", "new"].map(|path| Link {
            path: folder.path().join(path),
            destination: folder.path().join("new"),
        });
        let plan = Plan {
            links: links.to_vec(),
            files: files.collect(),
            ..Plan::default()
        };
        let (script, contents) = script(&plan);
        let input = folder.path().join("input");
        fs::write(&input, contents).unwrap();
        let status = Command::new("sh")
            .arg("-c")
            .arg(script)
            .stdin(fs::File::open(input).unwrap())
            .status()
            .unwrap();
        assert!(status.success());
        for file in &plan.files {
            assert_eq!(fs::read(&file.target).unwrap(), file.content);
            let mode = fs::metadata(&file.target).unwrap().permissions().mode();
            assert_eq!(mode & 0o100 != 0, file.executable);
        }
        assert_eq!(fs::read_dir(folder.path().join("link")).unwrap().count(), 3);
    }
}
