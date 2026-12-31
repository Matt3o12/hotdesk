//! Copies what the user has written for the agent on the host into a VM with another state.
//!
//! An agent may be able to write to the folder on the host, so no link in it is followed there. The VM gets the link
//! instead, or a copy from the Nix store.

use std::{
    ffi::{OsStr, OsString},
    fs::{self, File as HostFile},
    io::Read,
    os::{
        fd::OwnedFd,
        unix::ffi::{OsStrExt, OsStringExt},
    },
    path::{Path, PathBuf},
};

use hotdesk_files::open_plain;
use hotdesk_rules::{File, HOME, Link, Rule};
use hotdesk_ssh::line;
use rustix::{
    fs::{AtFlags, Dir, FileType, Mode, OFlags, fstat, openat, readlinkat, statat},
    io::Result,
};

use crate::{Copies, links};

/// Below the home folder in the VM. The copies wait there until the state is mounted.
const STAGED: &str = ".hotdesk/from-host";

/// All files need space in the VM's memory for a moment.
const MAX_FILES: usize = 2000;
const MAX_BYTES: u64 = 32 << 20;
const MAX_DEPTH: usize = 16;
const MAX_STEPS: usize = 10_000;

/// An agent does not need it, and it can be large.
const SKIPPED: &str = ".git";

const OPEN: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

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

/// Reads a file of the user, or one in the Nix store that a link leads to. Follows no other link, also not on the way.
/// `name` is relative to the folder, which has to be free of links.
pub fn read_plain(folder: &Path, name: &Path, max: u64, copies: &Copies) -> Option<Vec<u8>> {
    let path = folder.join(name);
    let parent = OwnedFd::from(open_plain(path.parent()?).ok()?);
    let entry = path.file_name()?;
    if let Ok(destination) = readlinkat(&parent, entry, Vec::new()) {
        let destination = PathBuf::from(OsString::from_vec(destination.into_bytes()));
        return copies
            .contains(&destination)
            .then(|| copies.read(&destination))?;
    }
    let file = HostFile::from(openat(&parent, entry, OPEN, Mode::empty()).ok()?);
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > max {
        return None;
    }
    let mut content = Vec::new();
    file.take(max).read_to_end(&mut content).ok()?;
    Some(content)
}

/// Lets files of the state look empty in the VM. `state` is the folder on the host, without links, and `place` leads to it
/// in the VM. `is_same` is whether the VM also has it at the path of the host.
///
/// This fails if the VM sees one of the files in another folder as well, such as the project. It would be empty there, too,
/// and the agent could add that to a commit.
pub fn hide(
    state: &Path,
    place: &Path,
    is_same: bool,
    names: &[&str],
    visible: &[PathBuf],
) -> anyhow::Result<[Rule; 2]> {
    let empty = Path::new(HOME).join(".hotdesk/empty");
    let mut script = HIDE.to_owned();
    for name in names {
        let file = state.join(name);
        if let Some(folder) = other_folder(state, is_same, &file, visible) {
            anyhow::bail!(
                "global-instructions does not work here. It hides {} from the agent, but this file is also in {}, where \
                 the VM would see it empty as well",
                file.display(),
                folder.display()
            );
        }
        script.push_str(&call("hide_file", &[&empty, &place.join(name)]));
    }
    Ok([Rule::File(File::new(empty, [])), Rule::Script(script)])
}

/// Calls a function of a script for the VM's root. Whatever is in the paths, they stay arguments.
fn call(function: &'static str, paths: &[&Path]) -> String {
    let paths: Vec<_> = paths.iter().map(|path| path.to_string_lossy()).collect();
    let paths: Vec<_> = paths.iter().map(|path| &**path).collect();
    line(function, &paths)
}

/// Another folder of the VM that has this place of the state in it
fn other_folder<'a>(
    state: &Path,
    is_same: bool,
    file: &Path,
    visible: &'a [PathBuf],
) -> Option<&'a Path> {
    file.symlink_metadata().ok()?;
    let usual = file.parent()?;
    let real = fs::canonicalize(usual).ok()?;
    // Without a link, the file is only somewhere else if the state has the same path in the VM as on the host.
    if real == usual && !is_same {
        return None;
    }
    let mut others: Vec<_> = visible
        .iter()
        .filter(|other| real.starts_with(other))
        .collect();
    // The state itself is one of them, and the project can be the same folder.
    if let Some(own) = others.iter().position(|other| *other == state) {
        others.remove(own);
    }
    others.first().map(|other| other.as_path())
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
    pub broken: Vec<PathBuf>,
    /// What is too large, or more than fits
    pub left_out: Vec<PathBuf>,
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
                let Some(destination) =
                    links::destination(self.folder, self.place, name, visible, copies)
                else {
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

/// A function for the VM's root. A link itself is covered, and not the file that it leads to. That can be in the project.
const HIDE: &str = r#"hide_file() {
    [ ! -L "$2" ] && [ ! -f "$2" ] || mount --no-canonicalize --bind -- "$1" "$2"
}
"#;

/// Functions for the VM's root. The state can contain anything at these places, for example links, but nothing that the
/// user needs. Another session can do the same at this moment.
const COVER: &str = r#"need_folder() {
    if [ -L "$1" ] || [ ! -d "$1" ]; then
        rm -rf -- "$1"
        runuser -u agent -- mkdir -p -- "$1"
    fi
}
cover_folder() {
    [ -d "$1" ] || { rm -f -- "$1"; runuser -u agent -- mkdir -p -- "$1"; }
    # Otherwise, a link there would decide where this ends up.
    need_folder "$(dirname -- "$2")"
    need_folder "$2"
    mount --bind -- "$1" "$2"
}
cover_file() {
    need_folder "$(dirname -- "$2")"
    if [ -L "$2" ] || [ ! -f "$2" ]; then
        rm -rf -- "$2"
        runuser -u agent -- touch -- "$2"
    fi
    mount --bind -- "$1" "$2"
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Programs;
    use std::os::unix::fs::{PermissionsExt, symlink};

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

    #[test]
    fn only_the_state_itself_is_hidden() {
        let host = Host::new();
        for file in [
            "state/RULES.md",
            "state/config/RULES.md",
            "project/a/RULES.md",
        ] {
            host.write(file, "text");
        }
        let project = host.root.join("project");
        let hide_in = |state: &Path, is_same, visible: &[&Path]| {
            let visible: Vec<_> = visible.iter().map(|path| path.to_path_buf()).collect();
            let names = ["RULES.md", "config/RULES.md"];
            let rules = hide(state, Path::new(PLACE), is_same, &names, &visible)?;
            let [_, Rule::Script(script)] = rules else {
                panic!("no script");
            };
            anyhow::Ok(script)
        };
        let state = &host.state;
        for is_same in [true, false] {
            let script = hide_in(state, is_same, &[&project, state]).unwrap();
            assert!(script.contains(" '/home/agent/.tool/config/RULES.md'\n"));
        }
        // The project contains the state, or is the same folder.
        for other in [&host.root, state] {
            let error = hide_in(state, true, &[other, state]).unwrap_err();
            assert!(error.to_string().contains("state/RULES.md"), "{error}");
            hide_in(state, false, &[other, state]).unwrap();
        }

        // Only the link itself is covered then.
        fs::remove_file(state.join("RULES.md")).unwrap();
        symlink(project.join("a/RULES.md"), state.join("RULES.md")).unwrap();
        hide_in(state, false, &[&project, state]).unwrap();
        // This would be in the project.
        fs::remove_dir_all(state.join("config")).unwrap();
        symlink(project.join("a"), state.join("config")).unwrap();
        for is_same in [true, false] {
            let error = hide_in(state, is_same, &[&project, state]).unwrap_err();
            assert!(error.to_string().contains("config/RULES.md"), "{error}");
        }
        hide_in(state, true, &[state]).unwrap();
    }
}

#[cfg(test)]
mod integration {
    use super::*;
    use crate::Programs;
    use std::process::Command;

    /// Only names what root would do.
    const STUBS: &str = r#"
        report() { printf '<%s>' "$@"; echo; }
        mount() { report mount "$@"; }
        rm() { report rm "$@"; }
        runuser() { report runuser "$@"; }
    "#;

    fn run(script: &str) -> String {
        let folder = tempfile::tempdir().unwrap();
        let output = Command::new("sh")
            .args(["-euc", &format!("{STUBS}{script}")])
            .current_dir(folder.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stderr, b"");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    fn names_stay_arguments_for_root() {
        let folder = tempfile::tempdir().unwrap();
        let state = fs::canonicalize(folder.path()).unwrap();
        let programs = Programs::new("");
        for name in [
            "a b",
            "a; touch b",
            "it's; touch b; '",
            "$(touch b)",
            "`touch b`",
            "a\ntouch b",
            "\"$HOME\" *",
            "-rf",
        ] {
            fs::write(state.join(name), "text").unwrap();
            // The place in the VM is the same folder, so that the file is there.
            let rules = hide(&state, &state, true, &[name], &[]).unwrap();
            let [_, Rule::Script(script)] = rules else {
                panic!("no script");
            };
            let file = state.join(name);
            let empty = "/home/agent/.hotdesk/empty";
            let expected = format!(
                "<mount><--no-canonicalize><--bind><--><{empty}><{}>\n",
                file.display()
            );
            assert_eq!(run(&script), expected);

            let kept = Kept::ForVms(Path::new("/states/a"));
            let mut from = FromHost::new(&state, &state, kept, &[]);
            from.need_folder(name);
            from.add_file(name, "");
            from.add_tree(name, &mut Copies::new(&programs));
            let Some(Rule::Script(script)) = from.into_rules().last() else {
                panic!("no script");
            };
            let output = run(&script);
            let file = file.display();
            let staged = format!("/home/agent/.hotdesk/from-host/{name}");
            for expected in [
                format!("<rm><-rf><--><{file}>\n"),
                format!("<runuser><-u><agent><--><mkdir><-p><--><{file}>\n"),
                format!("<mount><--bind><--><{staged}><{file}>\n"),
            ] {
                assert!(output.contains(&expected), "{output}");
            }
        }
    }
}
