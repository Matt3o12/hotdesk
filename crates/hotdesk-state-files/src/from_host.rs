//! Copies what the user has written for the agent on the host into a VM with another state.
//!
//! An agent may be able to write to the folder on the host, so no link in it is followed there. The VM gets the link
//! instead, or a copy from the Nix store.

use std::{
    ffi::OsStr,
    fs::File as HostFile,
    io::Read,
    os::{fd::OwnedFd, unix::ffi::OsStrExt},
    path::{Path, PathBuf},
};

use hotdesk_files::open_plain;
use hotdesk_rules::{File, HOME, Link, Rule};
use rustix::{
    fs::{AtFlags, Dir, FileType, Mode, OFlags, fstat, openat, statat},
    io::Result,
};

use crate::{
    Copies, call,
    links::{View, shorten, warn_about_links},
    read::OPEN,
};

/// Below the home folder in the VM. The copies wait there until the state is mounted.
const STAGED: &str = ".hotdesk/from-host";

/// All files need space in the VM's memory for a moment.
const MAX_FILES: usize = 2000;
const MAX_BYTES: u64 = 32 << 20;
const MAX_DEPTH: usize = 16;
const MAX_STEPS: usize = 10_000;

/// An agent does not need it, and it can be large.
const SKIPPED: &str = ".git";

/// Where the state of the agent stays after the session
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept<'a> {
    /// In the folder of the user that the settings come from as well
    WithUser,
    /// In this folder on the host, which only VMs use
    ForVms(&'a Path),
    /// Nowhere
    Lost,
}

/// Copies for one VM. They hide what is at the same place in the state, so what an agent has put there has no effect.
#[derive(Debug)]
pub struct FromHost<'a> {
    folder: &'a Path,
    /// Where the state is in the VM
    place: &'a Path,
    /// Where the copies are first. Nothing if there is no other state in the VM that they have to hide.
    staged: Option<PathBuf>,
    /// The folders of the host that the VM sees at the same path
    visible: Vec<PathBuf>,
    rules: Vec<Rule>,
    script: String,
    files: usize,
    bytes: u64,
    steps: usize,
    /// Links that do not work in the VM, relative to the folder
    broken: Vec<PathBuf>,
    /// What is too large, or more than fits
    left_out: Vec<PathBuf>,
}

impl<'a> FromHost<'a> {
    /// `folder` is the one of the host, without links. It does not have to exist.
    pub fn new(folder: &'a Path, place: &'a Path, kept: Kept, visible: &[PathBuf]) -> Self {
        Self {
            folder,
            place,
            staged: matches!(kept, Kept::ForVms(_)).then(|| Path::new(HOME).join(STAGED)),
            visible: visible.to_vec(),
            rules: Vec::new(),
            script: String::new(),
            files: 0,
            bytes: 0,
            steps: 0,
            broken: Vec::new(),
            left_out: Vec::new(),
        }
    }

    /// The folders of the host that lead to something in the VM, once these trees are copied. Everything else in the
    /// folder is missing there.
    pub fn visible(&self, trees: &[&str]) -> Vec<PathBuf> {
        let trees = trees.iter().map(|tree| self.folder.join(tree));
        self.visible.iter().cloned().chain(trees).collect()
    }

    /// Copies a folder with everything in it. In the VM it is empty if it is missing on the host.
    pub fn add_tree(&mut self, name: &str, copies: &mut Copies) {
        let visible = self.visible(&[name]);
        let path = Path::new(name);
        let parent = path.parent().unwrap_or(Path::new(""));
        if let (Ok(parent), Some(entry)) = (open_plain(&self.folder.join(parent)), path.file_name())
        {
            self.copy(&parent.into(), entry, path, 0, &visible, copies);
        }
        self.cover("cover_folder", name);
    }

    /// Creates a folder in another state if it is missing there. A new one is empty.
    pub fn need_folder(&mut self, name: &str) {
        if self.staged.is_some() {
            let place = self.place.join(name);
            self.script.push_str(&call("need_folder", &[&place]));
        }
    }

    /// Uses this content for a file, whatever is on the host.
    pub fn add_file(&mut self, name: &str, content: impl Into<Vec<u8>>) {
        self.push(Path::new(name), content.into(), false);
        self.cover("cover_file", name);
    }

    /// Copies something directly in the folder that is no folder. A link can lead into one of the trees.
    pub fn copy_file(&mut self, name: &str, trees: &[&str], copies: &mut Copies) {
        let Ok(folder) = open_plain(self.folder) else {
            return;
        };
        let before = self.rules.len();
        let visible = self.visible(trees);
        let (entry, path) = (OsStr::new(name), Path::new(name));
        self.copy(&folder.into(), entry, path, 0, &visible, copies);
        if self.rules.len() > before {
            self.cover("cover_file", name);
        }
    }

    /// What the user should know about the files that are missing in the VM
    pub fn warnings(&self, agent: &str) -> Vec<String> {
        let left_out = (!self.left_out.is_empty()).then(|| {
            format!(
                "{agent} does not get everything in {}, because it is too much to copy. These are missing: {}",
                self.folder.display(),
                shorten(&self.left_out)
            )
        });
        let broken = warn_about_links(agent, &self.broken);
        broken.into_iter().chain(left_out).collect()
    }

    pub fn into_rules(self) -> impl Iterator<Item = Rule> {
        let script =
            (!self.script.is_empty()).then(|| Rule::Script(format!("{COVER}{}", self.script)));
        self.rules.into_iter().chain(script)
    }

    fn target(&self, name: &Path) -> PathBuf {
        self.staged.as_deref().unwrap_or(self.place).join(name)
    }

    fn push(&mut self, name: &Path, content: Vec<u8>, executable: bool) {
        self.files += 1;
        self.rules.push(Rule::File(File {
            target: self.target(name),
            content,
            executable,
        }));
    }

    fn cover(&mut self, function: &'static str, name: &str) {
        if self.staged.is_some() {
            let (copy, place) = (self.target(Path::new(name)), self.place.join(name));
            self.script.push_str(&call(function, &[&copy, &place]));
        }
    }

    /// `name` is the same as `entry`, but relative to the whole folder.
    fn copy(
        &mut self,
        parent: &OwnedFd,
        entry: &OsStr,
        name: &Path,
        depth: usize,
        visible: &[PathBuf],
        copies: &mut Copies,
    ) {
        self.steps += 1;
        if self.steps > MAX_STEPS {
            if self.steps == MAX_STEPS + 1 {
                self.left_out.push(name.to_owned());
            }
            return;
        }
        let Ok(metadata) = statat(parent, entry, AtFlags::SYMLINK_NOFOLLOW) else {
            return;
        };
        match FileType::from_raw_mode(metadata.st_mode) {
            FileType::Symlink => {
                let view = View {
                    state: self.folder,
                    mounted: self.place,
                    visible,
                };
                let Some(destination) = view.destination(name, copies) else {
                    self.broken.push(name.to_owned());
                    return;
                };
                self.rules.push(Rule::Link(Link {
                    path: self.target(name),
                    destination,
                }));
            }
            FileType::Directory if depth < MAX_DEPTH => {
                let entries = openat(parent, entry, OPEN | OFlags::DIRECTORY, Mode::empty())
                    .and_then(|folder| Ok((names(&folder)?, folder)));
                let Ok((names, folder)) = entries else {
                    self.left_out.push(name.to_owned());
                    return;
                };
                for entry in names.iter().map(|entry| OsStr::from_bytes(entry)) {
                    let name = name.join(entry);
                    self.copy(&folder, entry, &name, depth + 1, visible, copies);
                }
            }
            FileType::Directory => self.left_out.push(name.to_owned()),
            FileType::RegularFile => self.copy_plain_file(parent, entry, name),
            _ => {}
        }
    }

    fn copy_plain_file(&mut self, parent: &OwnedFd, entry: &OsStr, name: &Path) {
        let Ok(file) = openat(parent, entry, OPEN, Mode::empty()) else {
            return;
        };
        // It can be another one by now.
        let Ok(metadata) = fstat(&file) else {
            return;
        };
        if FileType::from_raw_mode(metadata.st_mode) != FileType::RegularFile {
            return;
        }
        let left = MAX_BYTES - self.bytes;
        let mut content = Vec::new();
        let read = HostFile::from(file)
            .take(left + 1)
            .read_to_end(&mut content);
        let length = content.len() as u64;
        if read.is_err() || length > left || self.files >= MAX_FILES {
            self.left_out.push(name.to_owned());
            return;
        }
        self.bytes += length;
        self.push(name, content, metadata.st_mode & 0o100 != 0);
    }
}

/// Without `.git`, and sorted, so that the same files are always the first ones
fn names(folder: &OwnedFd) -> Result<Vec<Vec<u8>>> {
    let mut names = Vec::new();
    for entry in Dir::read_from(folder)?.take(MAX_STEPS) {
        let name = entry?.file_name().to_bytes().to_owned();
        if ![b"." as &[u8], b"..", SKIPPED.as_bytes()].contains(&name.as_slice()) {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

/// Functions for the VM's root
const COVER: &str = include_str!("cover.sh");

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Programs;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    const PLACE: &str = "/home/agent/.tool";

    struct Host {
        _folder: tempfile::TempDir,
        root: PathBuf,
        state: PathBuf,
    }

    impl Host {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let root = fs::canonicalize(folder.path()).unwrap();
            let state = root.join("state");
            let host = Self {
                _folder: folder,
                root,
                state,
            };
            host.write("secret", "top-secret");
            host.write("state/skills/a/SKILL.md", "a skill");
            host
        }

        fn write(&self, path: &str, content: &str) {
            let path = self.root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }

        fn from(&self, kept: Kept) -> FromHost<'_> {
            FromHost::new(&self.state, Path::new(PLACE), kept, &[])
        }
    }

    fn copies<'a>(host: &'a Host, programs: &'a Programs) -> Copies<'a> {
        Copies::of(&host.root, programs)
    }

    fn files(rules: &[Rule]) -> Vec<(&str, &[u8])> {
        let files = rules.iter().filter_map(|rule| match rule {
            Rule::File(file) => Some((file.target.to_str().unwrap(), &*file.content)),
            _ => None,
        });
        files.collect()
    }

    #[test]
    fn a_lost_state_gets_the_copies_directly() {
        let host = Host::new();
        let run = host.state.join("skills/a/run");
        fs::write(&run, "x").unwrap();
        fs::set_permissions(&run, fs::Permissions::from_mode(0o755)).unwrap();
        host.write("state/skills/a/.git/config", "large");
        host.write("state/other/file", "of the agent");
        let programs = Programs::new("");
        let mut from = host.from(Kept::Lost);
        from.add_tree("skills", &mut Copies::new(&programs));
        from.add_tree("missing", &mut Copies::new(&programs));
        from.add_file("settings.json", "{}");
        let rules: Vec<_> = from.into_rules().collect();
        assert_eq!(
            files(&rules),
            [
                ("/home/agent/.tool/skills/a/SKILL.md", b"a skill" as &[u8]),
                ("/home/agent/.tool/skills/a/run", b"x"),
                ("/home/agent/.tool/settings.json", b"{}"),
            ]
        );
        assert_eq!(rules.len(), 3);
        assert!(matches!(&rules[1], Rule::File(file) if file.executable));
    }

    #[test]
    fn a_kept_state_never_contains_the_copies() {
        let host = Host::new();
        let programs = Programs::new("");
        let mut from = host.from(Kept::ForVms(Path::new("/states/a")));
        from.need_folder("data");
        from.add_tree("skills", &mut Copies::new(&programs));
        from.add_tree("config/rules", &mut Copies::new(&programs));
        from.add_file("settings.json", "{}");
        let rules: Vec<_> = from.into_rules().collect();
        assert!(
            files(&rules)
                .iter()
                .all(|(path, _)| path.starts_with("/home/agent/.hotdesk/from-host/"))
        );
        let Some(Rule::Script(script)) = rules.last() else {
            panic!("no script");
        };
        let calls = script.strip_prefix(COVER).unwrap();
        assert_eq!(
            calls,
            "need_folder '/home/agent/.tool/data'\n\
             cover_folder '/home/agent/.hotdesk/from-host/skills' '/home/agent/.tool/skills'\n\
             cover_folder '/home/agent/.hotdesk/from-host/config/rules' '/home/agent/.tool/config/rules'\n\
             cover_file '/home/agent/.hotdesk/from-host/settings.json' '/home/agent/.tool/settings.json'\n"
        );
    }

    #[test]
    fn links_are_only_copied_as_links() {
        let host = Host::new();
        let link = |destination: &Path, name: &str| {
            let path = host.state.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            symlink(destination, path).unwrap();
        };
        link(Path::new("a"), "skills/same");
        link(&host.root.join("secret"), "skills/secret");
        link(Path::new("../../secret"), "skills/relative");
        link(Path::new("../other"), "skills/not-copied");
        host.write("state/other/file", "");
        link(&host.root, "whole");
        link(&host.root, "parent");
        let programs = Programs::new("");
        let mut from = host.from(Kept::Lost);
        for tree in ["skills", "whole", "parent/state"] {
            from.add_tree(tree, &mut Copies::new(&programs));
        }
        assert_eq!(
            from.broken,
            [
                "skills/not-copied",
                "skills/relative",
                "skills/secret",
                "whole"
            ]
            .map(PathBuf::from)
        );
        let rules: Vec<_> = from.into_rules().collect();
        assert_eq!(files(&rules).len(), 1);
        let links = rules.iter().filter_map(|rule| match rule {
            Rule::Link(link) => Some((link.path.to_str()?, link.destination.to_str()?)),
            _ => None,
        });
        assert_eq!(
            links.collect::<Vec<_>>(),
            [("/home/agent/.tool/skills/same", "a")]
        );
    }

    #[test]
    fn links_into_the_store_come_with_their_files() {
        let host = Host::new();
        // The whole folder of the test takes the place of the store.
        host.write("package/SKILL.md", "from the store");
        symlink(host.root.join("package"), host.state.join("skills/b")).unwrap();
        let programs = Programs::new("");
        let mut copies = copies(&host, &programs);
        let mut from = host.from(Kept::Lost);
        from.add_tree("skills", &mut copies);
        symlink(
            host.root.join("package/SKILL.md"),
            host.state.join("run.sh"),
        )
        .unwrap();
        from.copy_file("run.sh", &["skills"], &mut copies);
        assert_eq!(from.broken, [] as [PathBuf; 0]);
        let place = Path::new(PLACE).join("run.sh");
        assert!(
            from.rules
                .iter()
                .any(|rule| matches!(rule, Rule::Link(link) if link.path == place))
        );
        let stored: Vec<_> = copies.into_files().collect();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].content, b"from the store");
    }

    #[test]
    fn there_can_be_too_much() {
        let host = Host::new();
        let size = usize::try_from(MAX_BYTES).unwrap();
        host.write("state/large/1", &" ".repeat(size));
        host.write("state/large/2", "more");
        rustix::fs::mkfifoat(rustix::fs::CWD, host.state.join("large/pipe"), 0o600.into()).unwrap();
        let programs = Programs::new("");
        let mut from = host.from(Kept::Lost);
        from.add_tree("large", &mut Copies::new(&programs));
        assert_eq!(from.left_out, [Path::new("large/2")]);
        assert_eq!(from.into_rules().count(), 1);
    }
}
