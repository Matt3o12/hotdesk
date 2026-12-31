//! Applies rules in a VM.
//!
//! Everything happens in one step, because each login costs time.

use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    iter,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
    time::Duration,
};

use hotdesk_rules::{Access, Finish, HOME, Kept, Mount, Plan, USER, quote};

/// The name of a mount for the VM and the platform. It depends on the position in the plan.
pub fn tag(position: usize) -> String {
    format!("share-{position}")
}

/// The device with all mounts in [`Plan::together`]. Each folder is in there under its position in the plan.
pub const TOGETHER: &str = "together";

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

const OPEN_TOGETHER: &str = include_str!("open-together.sh");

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
///
/// The order matters. Files and links come first, because the plan has none in a folder of the host, and creating them can
/// not change one that way. What covers something in a folder of the host needs that folder, and a cache can even be in one.
/// The scripts of the rules find everything else in place.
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
        script.line(&format!("{source} >"), &[target]);
        if file.executable {
            script.line("chmod +x", &[target]);
        }
        if belongs_to_user {
            script.line(&format!("chown {USER}:"), &[target]);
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
        script.line("ln -s --", &[link.destination.as_os_str(), path]);
    }
    script.mount(plan);
    for (file, cover) in covering {
        script.line(
            "mount --bind --",
            &[cover.as_os_str(), file.target.as_os_str()],
        );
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
    let targets: Vec<_> = plan
        .mounts
        .iter()
        .filter(|mount| mount.access == Access::Writable)
        .map(|mount| mount.target.as_os_str())
        .collect();
    let mut script = Script(OsString::new());
    script.line("sync -f --", &targets);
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
/// prints. `services` is how long all services together may take to stop, so that there is time left for the disks.
pub fn save_caches(plan: &Plan, services: Duration) -> OsString {
    let count = u32::try_from(plan.service_data.len()).unwrap_or(u32::MAX);
    let limit = services / count.max(1);
    // Without any limit, "timeout" would wait for ever.
    let limit = limit.max(Duration::from_millis(1)).as_secs_f64();
    let mut script = Script(format!("limit={limit:.3}\n").into());
    for (position, kept) in plan.kept().into_iter().enumerate() {
        if let Kept::ServiceData(data) = kept {
            for (name, value) in [("finish", data.finish), ("kept", &data.kept.join(" "))] {
                script.0.push(format!("{name}_{position}="));
                script.0.push(quote(value.as_ref()));
                script.0.push("\n");
            }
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

/// A path as a table of mounts needs it, with numbers for everything that has a meaning there.
fn table_field(path: &Path) -> OsString {
    let mut field = Vec::new();
    for byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_whitespace() || b"\\#\"'\x0b".contains(byte) {
            field.extend(format!("\\{byte:03o}").bytes());
        } else {
            field.push(*byte);
        }
    }
    OsString::from_vec(field)
}

struct Script(OsString);

impl Script {
    /// The same as [`hotdesk_rules::line`], but the words can be paths that are no text.
    fn line(&mut self, command: &str, words: &[&OsStr]) {
        self.0.push(command);
        for word in words {
            self.0.push(" ");
            self.0.push(quote(word));
        }
        self.0.push("\n");
    }

    /// All folders of the host
    fn mount(&mut self, plan: &Plan) {
        let mut together = plan.together().peekable();
        if together.peek().is_some() {
            self.0.push(OPEN_TOGETHER);
            for (position, Mount { target, .. }) in together {
                self.line(&format!("add_folder {position}"), &[&table_field(target)]);
            }
            self.0.push("show_folders\n");
        }
        for (position, mount) in plan.apart() {
            // The host decides about the access. This only makes the VM say so in advance.
            let access = if mount.access == Access::Writable {
                "rw"
            } else {
                "ro"
            };
            let tag = tag(position);
            let command = format!("mount -t virtiofs -o {access} {tag}");
            self.line(&command, &[mount.target.as_os_str()]);
        }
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
                    self.line(&format!("open_caches {position}"), &[key.as_ref()]);
                    for cache in plan.caches.iter().filter(|cache| cache.key == key) {
                        self.show_cache(&cache.name, &cache.target);
                    }
                }
                Kept::ServiceData(data) => {
                    let words = [data.title.as_ref(), data.name.as_ref()];
                    self.line(&format!("open_service_data {position}"), &words);
                    let kept = data.kept.iter().map(OsStr::new);
                    let words: Vec<_> = iter::once(data.folder.as_os_str()).chain(kept).collect();
                    self.line("show_service_data", &words);
                }
            }
            self.0.push("start_caches\n");
        }
    }

    fn show_cache(&mut self, name: &str, target: &Path) {
        let (name, target, user) = (name.as_ref(), target.as_os_str(), USER.as_ref());
        self.line("check_place", &[name, target]);
        self.line("create_place", &[target, user]);
        self.line("show_cache", &[name, target, user]);
    }

    /// Creates folders with their parents. Those in the home folder belong to the user.
    fn create<'a>(&mut self, folders: impl Iterator<Item = &'a Path>) {
        let (in_home, others): (BTreeSet<_>, BTreeSet<_>) =
            folders.partition(|folder| folder.starts_with(HOME));
        let others: Vec<_> = others.into_iter().map(Path::as_os_str).collect();
        for folders in others.chunks(FOLDERS_AT_ONCE) {
            self.line("mkdir -p --", folders);
        }
        // Each parent has to be named, because the owner is only set for these. In this order,
        // they come first.
        let in_home: BTreeSet<_> = in_home
            .into_iter()
            .flat_map(Path::ancestors)
            .filter(|folder| folder.starts_with(HOME) && *folder != Path::new(HOME))
            .collect();
        if !in_home.is_empty() {
            let folders: Vec<_> = in_home.into_iter().map(Path::as_os_str).collect();
            self.line(&format!("install -d -o {USER} -g {USER} --"), &folders);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_rules::{Cache, File, Link, ServiceData};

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
                r"mkdir -p -- '/it'\''s'",
                r"mount -t virtiofs -o ro share-0 '/it'\''s'",
                r"mount -t virtiofs -o rw share-1 '/it'\''s/in'",
            ]
        );
        let sync = "sync -f -- '/it'\\''s/in'\nstatus=$?\n";
        assert_eq!(flush(&plan), format!("{sync}exit \"$status\"\n").as_str());

        let finish = |is_needed| Finish {
            title: "",
            loss: "",
            is_needed,
            script: "",
        };
        let plan = Plan {
            finishes: vec![finish("false"), finish("true"), finish("[ -e a ]")],
            ..plan
        };
        let expected = format!(
            "{sync}if false; then echo 0; fi\nif true; then echo 1; fi\nif [ -e a ]; then echo 2; fi\n\
             exit \"$status\"\n"
        );
        assert_eq!(flush(&plan), expected.as_str());
        let needed: Vec<_> = needed(&plan, b"1\nsomething else\n2\n")
            .iter()
            .map(|finish| finish.is_needed)
            .collect();
        assert_eq!(needed, ["true", "[ -e a ]"]);
    }

    #[test]
    fn folders_on_one_device_come_first() {
        let plan = Plan {
            mounts: vec![
                Mount::same_path(Path::new("/a b\\"), Access::Optional { together: true }),
                Mount::same_path(Path::new("/a b\\/project"), Access::Writable),
            ],
            ..Plan::default()
        };
        let lines = lines(&plan);
        assert_eq!(lines[0], r"mkdir -p -- '/a b\'");
        let end = lines.iter().rposition(|line| line == "}").unwrap() + 1;
        assert_eq!(
            lines[end..],
            [
                r"add_folder 0 '/a\040b\134'",
                "show_folders",
                r"mount -t virtiofs -o rw share-1 '/a b\/project'",
            ]
        );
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
                "install -d -o agent -g agent -- '/home/agent/.a' '/home/agent/.a/b'",
                "head -c 4 > '/home/agent/.a/b/file'",
                "chown agent: '/home/agent/.a/b/file'",
            ]
        );
    }

    #[test]
    fn files_and_links() {
        let link = Link {
            path: "/etc/it's".into(),
            destination: "/b".into(),
        };
        let plan = Plan {
            files: vec![
                File {
                    executable: true,
                    ..File::new("/a/1", "\0\n\n")
                },
                File::new("/a/2", ""),
                File::new("/a/3", "end"),
            ],
            links: vec![link],
            ..Plan::default()
        };
        assert_eq!(
            lines(&plan),
            [
                "mkdir -p -- '/a' '/etc'",
                "head -c 3 > '/a/1'",
                "chmod +x '/a/1'",
                ": > '/a/2'",
                "head -c 3 > '/a/3'",
                // Only if nothing is there
                r"[ -e '/etc/it'\''s' ] || [ -L '/etc/it'\''s' ] || ln -s -- '/b' '/etc/it'\''s'",
            ]
        );
        assert_eq!(script(&plan).1, b"\0\n\nend");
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
                "mkdir -p -- '/a' '/etc/hotdesk/covers'",
                "head -c 4 > '/etc/hotdesk/covers/0'",
                "chown agent: '/etc/hotdesk/covers/0'",
                "mount -t virtiofs -o rw share-0 '/a'",
                "mount --bind -- '/etc/hotdesk/covers/0' '/a/file'",
            ]
        );
    }

    #[test]
    fn caches_come_last_and_their_folders_belong_to_the_user() {
        let cache = |name: &str, key: &str, target: &str| Cache {
            name: name.into(),
            key: key.into(),
            target: target.into(),
            within: "/p".into(),
            extension: None,
            file: None,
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
                "open_caches 0 ':repo'",
                "check_place 'a' '/home/agent/.a/b'",
                "create_place '/home/agent/.a/b' 'agent'",
                "show_cache 'a' '/home/agent/.a/b' 'agent'",
                r"check_place 'c' '/p/it'\''s'",
                r"create_place '/p/it'\''s' 'agent'",
                r"show_cache 'c' '/p/it'\''s' 'agent'",
                "start_caches",
                "open_caches 1 'work'",
                "check_place 'b' '/p/b'",
                "create_place '/p/b' 'agent'",
                "show_cache 'b' '/p/b' 'agent'",
                "start_caches",
            ]
        );
    }

    #[test]
    fn a_service_has_a_disk_of_its_own() {
        let plan = Plan {
            caches: vec![Cache {
                name: "a".into(),
                key: ":repo".into(),
                target: "/p/a".into(),
                within: "/p".into(),
                extension: None,
                file: None,
            }],
            service_data: vec![ServiceData {
                name: "it",
                title: "the data",
                folder: "/var/lib/it".into(),
                kept: &["one", "two"],
                finish: "echo \"it's\" done",
            }],
            ..Plan::default()
        };
        assert_eq!(
            lines(&plan)[lines(&plan).len() - 3..],
            [
                "open_service_data 1 'the data' 'it'",
                "show_service_data '/var/lib/it' 'one' 'two'",
                "start_caches"
            ]
        );
        let script = save_caches(&plan, Duration::from_millis(1500))
            .into_string()
            .unwrap();
        let variables = r#"limit=1.500
finish_1='echo "it'\''s" done'
kept_1='one two'
"#;
        assert_eq!(script, [variables, KEEP_ONLY, SAVE_CACHES].concat());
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

/// Runs commands for the VM on this computer, with `sh`. They only change a temporary folder. What they ask the system is
/// a function here.
#[cfg(test)]
mod integration {
    use super::*;
    use hotdesk_rules::Link;
    use std::{fs, process::Command};

    /// An agent can choose the names of files in its state, and there are links with the same names.
    #[test]
    fn odd_names_of_links_stay_names() {
        let folder = tempfile::tempdir().unwrap();
        let inner = folder.path().join("in");
        let names = [
            "it's",
            "\"",
            "'; touch escaped; '",
            "$(touch escaped)",
            "`touch escaped`",
            "\ntouch escaped\n",
            "-rf",
            "] || touch escaped",
            "~",
            "*",
            "\\",
        ];
        #[cfg_attr(
            not(target_os = "linux"),
            expect(unused_mut, reason = "only Linux adds a name")
        )]
        let mut names: Vec<_> = names.map(OsString::from).into();
        // Other systems do not allow this.
        #[cfg(target_os = "linux")]
        names.push(OsString::from_vec(b"\xff'\xfe".to_vec()));
        let links = names.iter().map(|name| Link {
            path: inner.join(name),
            destination: Path::new("/missing").join(name),
        });
        let plan = Plan {
            links: links.collect(),
            ..Plan::default()
        };
        let mut command = Command::new("sh");
        command.current_dir(&folder).arg("-c").arg(script(&plan).0);
        assert!(command.status().unwrap().success());
        for link in &plan.links {
            assert_eq!(fs::read_link(&link.path).unwrap(), link.destination);
        }
        assert_eq!(fs::read_dir(&inner).unwrap().count(), names.len());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    }

    #[test]
    fn a_network_that_does_not_start_ends_the_wait() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("network");
        let wait = wait_for_network(file.to_str().unwrap());
        // Another path would be one of this computer.
        let words = wait.split([' ', '"', '(', ';', '=', '<', '>']);
        assert!(words.filter(|word| word.starts_with('/')).eq(file.to_str()));
        let run = |systemctl: &str| {
            let script = format!(
                "i=0; sleep() {{ i=$((i + 1)); [ $i -lt 1000 ] || exit 8; }}\n\
                 journalctl() {{ echo reason; }}\n\
                 systemctl() {{ {systemctl}; }}; PATH=/missing; {wait}"
            );
            let mut command = Command::new("sh");
            command.env_clear().env("HOME", folder.path());
            command.current_dir(&folder).args(["-c", &script]);
            let output = command.output().unwrap();
            let message = String::from_utf8(output.stderr).unwrap();
            (output.status.code(), message)
        };
        let message = "the network does not start: reason\n".to_owned();
        assert_eq!(run("true"), (Some(1), message));
        // It is started again, and works then.
        assert_eq!(run(": > network; false"), (Some(0), String::new()));
        assert_eq!(run("exit 9"), (Some(0), String::new()));
    }
}
