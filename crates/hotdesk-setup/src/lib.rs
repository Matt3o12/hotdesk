//! Applies rules in a VM.
//!
//! Everything happens in one step, because each login costs time.

use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    iter,
    os::unix::ffi::OsStringExt,
    path::Path,
};

use hotdesk_rules::{Access, Finish, HOME, Kept, Plan, USER};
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

/// How the VM recognises a disk with caches: by its position in [`Plan::kept`]. The platform has to pass this on as
/// its name, for which there are 20 bytes.
pub fn cache_disk(position: usize) -> String {
    format!("hotdesk-cache-{position}")
}

/// A function for both scripts
const KEEP_ONLY: &str = include_str!("keep-only.sh");
const MOUNT_CACHES: &str = include_str!("mount-caches.sh");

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
            Access::ReadOnly | Access::Readable | Access::Optional => "ro",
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
    script.show_caches(plan);
    for part in &plan.scripts {
        script.0.push(part);
    }
    (script.0, contents)
}

/// A script that returns once everything the VM has written to shared folders is on the host.
/// Only what programs write through mapped memory would be missing otherwise.
///
/// The VM's own disk is left out. It is about to be deleted, and could take long. The script also prints which parts of
/// [`Plan::finishes`] have something to do, for [`needed`].
pub fn flush(plan: &Plan) -> OsString {
    let mut script = Script("sync -f -- ".into());
    let targets: Vec<_> = plan
        .mounts
        .iter()
        .filter(|mount| mount.access == Access::Writable)
        .map(|mount| mount.target.as_os_str())
        .collect();
    script.line(&targets);
    script.0.push("status=$?\n");
    for (position, finish) in plan.finishes.iter().enumerate() {
        let condition = finish.is_needed;
        script
            .0
            .push(format!("if {condition}; then echo {position}; fi\n"));
    }
    script.0.push("exit \"$status\"\n");
    script.0
}

/// What has something to do at the end. `output` is what the script of [`flush`] has printed.
pub fn needed<'a>(plan: &'a Plan, output: &[u8]) -> Vec<&'a Finish> {
    let output = String::from_utf8_lossy(output);
    let is_needed = |position: usize| output.lines().any(|line| line == position.to_string());
    let finishes = plan.finishes.iter().enumerate();
    finishes
        .filter(|(position, _)| is_needed(*position))
        .map(|(_, finish)| finish)
        .collect()
}

/// A script for the end of a session with caches. It stops everything that still runs. [`Saved`] understands what it
/// prints.
pub fn save_caches(plan: &Plan) -> OsString {
    let mut script = Script(OsString::new());
    for (position, kept) in plan.kept().into_iter().enumerate() {
        if let Kept::ServiceData(data) = kept {
            script.0.push(format!("finish_{position}="));
            script.line(&[data.finish.as_ref()]);
            script.0.push(format!("kept_{position}="));
            script.line(&[data.kept.join(" ").as_ref()]);
        }
    }
    script.0.push(KEEP_ONLY);
    script.0.push(SAVE_CACHES);
    script.0
}

const SAVE_CACHES: &str = include_str!("save-caches.sh");

/// What the VM says about a disk with caches at the end
#[derive(Debug, PartialEq, Eq)]
pub enum Saved {
    Unchanged,
    /// It is complete and not in use any more.
    Ready,
    Failed(String),
}

impl Saved {
    /// `output` is what the script of [`save_caches`] has printed so far, and `position` that of the disk. Nothing if it does not say
    /// anything about this one.
    pub fn find(output: &str, position: usize) -> Option<Self> {
        // The last line can be incomplete.
        let lines = output.split_inclusive('\n');
        let mut lines = lines.filter_map(|line| line.strip_suffix('\n')?.split_once(' '));
        let (_, result) = lines.find(|(number, _)| *number == position.to_string())?;
        Some(match result {
            "unchanged" => Self::Unchanged,
            "ready" => Self::Ready,
            reason => Self::Failed(reason.to_owned()),
        })
    }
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

    /// Comes after everything else, because a cache can be in a shared folder.
    fn show_caches(&mut self, plan: &Plan) {
        let disks = plan.kept();
        if !disks.is_empty() {
            self.0.push(KEEP_ONLY);
            self.0.push(MOUNT_CACHES);
        }
        for (position, kept) in disks.into_iter().enumerate() {
            match kept {
                Kept::Caches(key) => {
                    self.0.push(format!("open_caches {position} "));
                    self.line(&[key.as_ref()]);
                    for cache in plan.caches.iter().filter(|cache| cache.key == key) {
                        self.show_cache(&cache.name, &cache.target);
                    }
                }
                Kept::ServiceData(data) => {
                    self.0.push(format!("open_service_data {position} "));
                    self.line(&[data.title.as_ref()]);
                    self.0.push("show_service_data ");
                    let kept = data.kept.iter().map(OsStr::new);
                    let words: Vec<_> = iter::once(data.folder.as_os_str()).chain(kept).collect();
                    self.line(&words);
                }
            }
            self.0.push("start_caches\n");
        }
    }

    fn show_cache(&mut self, name: &str, target: &Path) {
        let words = [OsStr::new(name), target.as_os_str()];
        self.0.push("check_place ");
        self.line(&words);
        self.0.push("create_place ");
        self.line(&[target.as_os_str(), USER.as_ref()]);
        self.0.push("show_cache ");
        self.line(&[&words[..], &[USER.as_ref()]].concat());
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
    use hotdesk_rules::{Cache, File, Link, Mount, ServiceData};
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
        process::Command,
    };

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
        let sync = "sync -f -- '/it'\\''s/in' \nstatus=$?\n";
        assert_eq!(flush(&plan), format!("{sync}exit \"$status\"\n").as_str());

        let finish = |is_needed| Finish {
            title: "",
            loss: "",
            is_needed,
            script: "",
        };
        let plan = Plan {
            finishes: vec![finish("false"), finish("true"), finish("[ -e / ]")],
            ..plan
        };
        let script = flush(&plan)
            .into_string()
            .unwrap()
            .replace(sync, "status=3\n");
        let output = std::process::Command::new("sh")
            .arg("-c")
            .arg(script)
            .output();
        let output = output.unwrap();
        assert_eq!(output.status.code(), Some(3));
        let needed: Vec<_> = needed(&plan, &output.stdout)
            .iter()
            .map(|finish| finish.is_needed)
            .collect();
        assert_eq!(needed, ["true", "[ -e / ]"]);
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

    #[test]
    fn caches_come_last_and_their_folders_belong_to_the_user() {
        let cache = |name: &str, key: &str, target: &str| Cache {
            name: name.into(),
            key: key.into(),
            target: target.into(),
            within: "/p".into(),
        };
        let mounts = vec![Mount::same_path(Path::new("/p"), Access::Writable)];
        let without = Plan {
            mounts: mounts.clone(),
            ..Plan::default()
        };
        assert_eq!(lines(&without).len(), 2);
        let plan = Plan {
            caches: vec![
                cache("a", ":repo", "/home/agent/.a/b"),
                cache("b", "work", "/p/b"),
                cache("c", ":repo", "/p/it's"),
            ],
            mounts,
            ..Plan::default()
        };
        let lines = lines(&plan);
        let calls = lines
            .iter()
            .position(|line| line.starts_with("open_caches 0"));
        assert_eq!(
            lines[calls.unwrap()..],
            [
                "open_caches 0 ':repo' ",
                "check_place 'a' '/home/agent/.a/b' ",
                "create_place '/home/agent/.a/b' 'agent' ",
                "show_cache 'a' '/home/agent/.a/b' 'agent' ",
                r"check_place 'c' '/p/it'\''s' ",
                r"create_place '/p/it'\''s' 'agent' ",
                r"show_cache 'c' '/p/it'\''s' 'agent' ",
                "start_caches",
                "open_caches 1 'work' ",
                "check_place 'b' '/p/b' ",
                "create_place '/p/b' 'agent' ",
                "show_cache 'b' '/p/b' 'agent' ",
                "start_caches",
            ]
        );
    }

    /// Runs a script with other folders than those of a VM, and without rights. Returns whether it succeeds
    /// and what it writes.
    fn run_in(root: &Path, script: &str) -> (bool, String) {
        let script = ["/run/hotdesk", "/sys/", "/proc/"]
            .into_iter()
            .fold(script.to_owned(), |script, folder| {
                script.replace(folder, &format!("{}{folder}", root.display()))
            });
        let output = Command::new("sh").arg("-c").arg(script).output().unwrap();
        let text = [output.stdout, output.stderr].concat();
        (output.status.success(), String::from_utf8(text).unwrap())
    }

    fn write(root: &Path, path: &str, content: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn temporary() -> (tempfile::TempDir, std::path::PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        (folder, root)
    }

    #[test]
    fn the_disk_is_found_by_its_name() {
        let (_folder, root) = temporary();
        for (disk, serial) in [
            ("vda", ""),
            ("vdb", "hotdesk-cache-10"),
            ("vdc", "hotdesk-cache-1"),
        ] {
            write(&root, &format!("sys/block/{disk}/serial"), serial);
        }
        write(&root, "sys/block/vdc/stat", "  1 2 3 4 5 6 777 8 9\n");
        fs::create_dir_all(root.join("run/hotdesk")).unwrap();
        let run = |mount: &str, number: u32, key: &str| {
            let script = format!(
                "set -eu\nmount() {{ {mount}; }}; sync() {{ :; }}\n{MOUNT_CACHES}\n\
                 open_caches {number} {key}\nstart_caches\ncat /run/hotdesk/caches/start"
            );
            run_in(&root, &script)
        };
        let (success, output) = run("echo \"$*\"", 1, ":repo");
        assert!(success, "{output}");
        let copy = root.join("run/hotdesk/caches/1");
        let mount = format!(
            "-t ext4 -o noatime,noinit_itable,nobarrier /dev/vdc {}\n1 vdc 777\n",
            copy.display()
        );
        assert_eq!(output, mount);
        assert!(copy.join(".opened").is_file());
        assert!(!run("true", 2, ":repo").0);
        for (key, command) in [
            (":repo", "delete"),
            (":worktree", "delete"),
            (":global", "delete --key :global"),
            ("work", "delete --key work"),
        ] {
            let expected = format!(
                "the caches with the key '{key}' are damaged. 'hotdesk cache {command}' deletes them\n"
            );
            assert_eq!(run("false", 1, key), (false, expected));
        }
    }

    #[test]
    fn links_and_files_are_refused_as_places() {
        let (_folder, root) = temporary();
        write(&root, "project/file", "");
        fs::create_dir(root.join("project/real")).unwrap();
        fs::create_dir(root.join("outside")).unwrap();
        for (link, destination) in [("link", "real"), ("out", "../outside"), ("broken", "gone")] {
            symlink(destination, root.join("project").join(link)).unwrap();
        }
        let check = |place: &str| {
            let place = root.join("project").join(place);
            let place = quote(place.as_os_str()).into_string().unwrap();
            run_in(
                &root,
                &format!("set -eu\n{MOUNT_CACHES}\ncheck_place name {place}"),
            )
        };
        for place in ["real", "real/a/b", "new", "it's new/a"] {
            assert_eq!(check(place), (true, String::new()), "{place}");
        }
        for (place, reason) in [
            ("link", "through a link"),
            ("link/a", "through a link"),
            ("out", "through a link"),
            ("out/a/b", "through a link"),
            ("broken", "through a link"),
            ("file", "not a folder"),
        ] {
            let (success, output) = check(place);
            assert!(!success && output.contains(reason), "{place}: {output}");
        }
    }

    #[test]
    fn only_missing_folders_are_created() {
        let (_folder, root) = temporary();
        fs::create_dir(root.join("a")).unwrap();
        fs::set_permissions(root.join("a"), fs::Permissions::from_mode(0o700)).unwrap();
        // The owner needs a real VM.
        let script = format!(
            "set -eu; umask 022\n\
             setpriv() {{ echo \"$1 $2 $3\"; shift 3; \"$@\"; }}\n{MOUNT_CACHES}\n\
             create_place {}/a/b/c agent",
            root.display()
        );
        let user = "--reuid=agent --regid=agent --clear-groups\n";
        for _ in 0..2 {
            assert_eq!(run_in(&root, &script), (true, user.to_owned()));
        }
        for (path, expected) in [("a", 0o700), ("a/b", 0o755), ("a/b/c", 0o755)] {
            let mode = root.join(path).metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, expected, "{path}");
        }
    }

    #[test]
    fn links_on_the_disk_are_refused() {
        let (_folder, root) = temporary();
        let copy = root.join("run/hotdesk/caches/0");
        write(&copy, "file", "");
        fs::create_dir_all(root.join("place")).unwrap();
        symlink("/", copy.join("link")).unwrap();
        symlink("gone", copy.join("broken")).unwrap();
        let show = |name: &str| {
            let place = root.join("place");
            let script = format!(
                "set -eu\nmount() {{ echo mounted; }}\ninstall() {{ mkdir \"$7\"; }}\n{MOUNT_CACHES}\n\
                 number=0 remedy=x\nshow_cache {name} {} agent",
                place.display()
            );
            run_in(&root, &script)
        };
        for name in ["link", "broken", "file"] {
            let (success, output) = show(name);
            assert!(
                !success && output.contains("not a folder any more"),
                "{output}"
            );
        }
        // This one is fine, but it does not appear where it should.
        let (success, output) = show("new");
        assert!(copy.join("new").is_dir());
        assert!(!success && output.starts_with("mounted\n"), "{output}");
        assert!(output.contains("something else has changed"), "{output}");
    }

    /// Runs the script for the end. Other processes end when they get this signal, and the disk is free
    /// after so many attempts.
    fn save(written: &str, signal: &str, attempts: u32) -> (bool, String, String) {
        let (_folder, root) = temporary();
        write(&root, "run/hotdesk/caches/start", "0 vdb 100\n");
        write(
            &root,
            "sys/block/vdb/stat",
            &format!(" 1 2 3 4 5 6 {written} 8\n"),
        );
        write(&root, "in-use", "");
        for (process, group) in [
            ("self", "/system.slice/ssh/hotdesk-ssh@9-a\\x2db.service"),
            ("9", "/system.slice/ssh/hotdesk-ssh@9-a\\x2db.service"),
            ("1", "/init.scope"),
            ("2", "/"),
            ("30", "/system.slice/ssh/hotdesk-ssh@1.service"),
            ("31", "/system.slice/ssh/hotdesk-ssh@1.service/nested"),
            ("40", "/system.slice/nix-daemon.service"),
        ] {
            write(
                &root,
                &format!("proc/{process}/cgroup"),
                &format!("0::{group}\n"),
            );
        }
        let script = format!(
            r#"
            log() {{ echo "$*" >> '{log}'; }}
            sync() {{ log "sync $1"; }}
            fstrim() {{ log fstrim; echo 'not supported'; echo 'not supported' >&2; return 1; }}
            perl() {{ [ ! -e '{in_use}' ]; }}
            sleep() {{ :; }}
            kill() {{
                log "$*"
                if [ "$2" = {signal} ]; then
                    shift 2
                    for process; do rm -r "/proc/$process"; done
                fi
            }}
            n=0
            umount() {{
                n=$((n + 1))
                [ "$n" -lt {attempts} ] || rm -f '{in_use}'
                false
            }}
            {SAVE_CACHES}"#,
            log = root.join("log").display(),
            in_use = root.join("in-use").display()
        );
        let (success, output) = run_in(&root, &script);
        let log = fs::read_to_string(root.join("log")).unwrap();
        (success, output, log)
    }

    /// Runs the script for a service that ends like this, and for another disk.
    fn finish(script: &'static str) -> String {
        let (_folder, root) = temporary();
        for (number, disk) in [(0, "vdb"), (1, "vdc")] {
            fs::create_dir_all(root.join(format!("run/hotdesk/caches/{number}/data"))).unwrap();
            write(
                &root,
                &format!("sys/block/{disk}/stat"),
                "1 2 3 4 5 6 9 8\n",
            );
        }
        write(&root, "run/hotdesk/caches/start", "0 vdb 1\n1 vdc 1\n");
        write(&root, "proc/self/cgroup", "0::/own\n");
        let plan = Plan {
            caches: vec![Cache {
                name: "a".into(),
                key: ":repo".into(),
                target: "/p/a".into(),
                within: "/p".into(),
            }],
            service_data: vec![ServiceData {
                name: "it",
                title: "the data",
                folder: "/var/lib/it".into(),
                kept: &["one", "two"],
                finish: script,
            }],
            ..Plan::default()
        };
        assert_eq!(
            lines(&plan)[lines(&plan).len() - 3..],
            [
                "open_service_data 1 'the data' ",
                "show_service_data '/var/lib/it' 'one' 'two' ",
                "start_caches"
            ]
        );
        let (success, output) = run_in(
            &root,
            &format!(
                "sync() {{ :; }}; fstrim() {{ :; }}; perl() {{ :; }}\n\
                 timeout() {{ shift; command timeout 1 \"$@\"; }}\n{}",
                save_caches(&plan).into_string().unwrap()
            ),
        );
        assert!(success, "{output}");
        // Both disks are saved at the same time.
        let mut lines: Vec<_> = output.lines().collect();
        lines.sort_unstable();
        lines.join("\n")
    }

    #[test]
    fn only_listed_folders_of_a_service_stay() {
        let (_folder, root) = temporary();
        for path in [
            "one/a",
            "two b/a",
            "one two/a",
            "three/one/a",
            ".hidden/a",
            "..x/a",
            "file",
        ] {
            write(&root, &format!("data/{path}"), "");
        }
        write(&root, "outside/a", "");
        symlink("../outside", root.join("data/two")).unwrap();
        let folder = root.join("data");
        let script = format!(
            "set -eu\n{KEEP_ONLY}\nkeep_only {} one two file",
            folder.display()
        );
        // Also if there is nothing to do
        for _ in 0..2 {
            assert_eq!(run_in(&root, &script), (true, String::new()));
            let left = fs::read_dir(&folder).unwrap();
            let left: Vec<_> = left.map(|entry| entry.unwrap().file_name()).collect();
            assert_eq!(left, ["one"]);
        }
        assert!(folder.join("one/a").exists() && root.join("outside/a").exists());
    }

    #[test]
    fn a_service_decides_whether_its_data_is_saved() {
        assert_eq!(
            finish("echo \"it's\" done; basename \"$PWD\""),
            "0 ready\n1 ready"
        );
        assert_eq!(finish("echo unchanged"), "0 ready\n1 unchanged");
        assert_eq!(finish("echo a; echo stuck; exit 1"), "0 ready\n1 stuck");
        assert_eq!(
            finish("mkfifo pipe; echo a; cat pipe"),
            "0 ready\n1 it took too long"
        );
        assert_eq!(
            finish("false; echo b"),
            "0 ready\n1 the service has not stopped"
        );
    }

    #[test]
    fn everything_is_stopped_before_the_caches_are_complete() {
        let expected = |success, output: &str, log: &str| (success, output.into(), log.into());
        assert_eq!(
            save("101", "TERM", 1),
            expected(
                true,
                "0 ready\n",
                "-s TERM 30 31\n-s CONT 30 31\nsync -f\nfstrim\nsync /dev/vdb\n"
            )
        );
        assert_eq!(
            save("100", "HUP", 1),
            expected(
                true,
                "0 unchanged\n",
                "-s TERM 30 31\n-s CONT 30 31\n-s HUP 30 31\nsync -f\n"
            )
        );
        // Others are only stopped if they are in the way.
        let (success, output, log) = save("101", "KILL", 2);
        assert!(success && output == "0 ready\n", "{output}");
        assert!(
            log.ends_with("-s KILL 30 31\nsync -f\nfstrim\n-s KILL 40\nsync /dev/vdb\n"),
            "{log}"
        );
        let (success, output, _) = save("101", "KILL", 1000);
        // The others can still be saved.
        assert!(success);
        assert_eq!(output, "0 something in the VM still uses them\n");
    }

    #[test]
    fn each_disk_has_its_own_result() {
        let output = "sync: a message\n1 ready\n10 unchanged\n2 is in use\n3 rea";
        let find = |position| Saved::find(output, position);
        assert_eq!(find(1), Some(Saved::Ready));
        assert_eq!(find(10), Some(Saved::Unchanged));
        assert_eq!(find(2), Some(Saved::Failed("is in use".into())));
        assert_eq!(find(0), None);
        assert_eq!(find(3), None);
    }
}
