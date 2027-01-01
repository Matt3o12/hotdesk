//! The files with settings: one for the user, and one for a project.

use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Error, Result, anyhow, ensure};
use hotdesk_notice::printable;
use rustix::fs::OFlags;

use crate::{
    Layer, ReturnMemory, Written,
    config::{EditorLayer, FileTable, GlobalOnly},
    profile::{Profiles, check_name},
};

/// More than anybody writes by hand.
const MAX_SIZE: u64 = 1 << 20;

/// How messages end about a value of the wrong kind, and what this is called in a file
const KINDS: [(&str, &str); 8] = [
    ("expected a map", "expected a table"),
    ("expected a sequence", "expected a list"),
    ("expected a string", "expected a text in quotes"),
    ("expected path string", "expected a path in quotes"),
    ("wanted string or table", "expected a text in quotes"),
    ("expected f64", "expected a number"),
    ("expected a nonzero u32", "expected a whole number above 0"),
    (
        "expected a nonzero u16",
        "expected a number from 1 to 65535",
    ),
];

/// The user has to read what is in the file of a project.
const MAX_PROJECT_SIZE: u64 = 1 << 16;

/// What the global file says.
#[derive(Debug, Default)]
pub struct Global {
    pub layer: Layer,
    pub profiles: Profiles,
    /// The folders of each project group, as the user has written them
    pub groups: BTreeMap<String, Vec<PathBuf>>,
    /// Whether hotdesk updates the system for VMs, which all projects share
    pub image_updates: Option<bool>,
    /// Whether VMs give memory back while they run, which depends on the host
    pub return_memory: Option<ReturnMemory>,
}

impl Global {
    /// Relative paths start at `folder`, usually the one that contains the file.
    pub fn read(path: &Path, folder: &Path, home: &Path) -> Result<Self> {
        read(path, MAX_SIZE, |content| {
            let (layer, only) = parse(content)?.split(folder, home);
            let GlobalOnly {
                profiles,
                project_groups,
                image_updates,
                return_memory,
                default_profile,
            } = only;
            let mut groups = BTreeMap::new();
            for (name, folders) in project_groups.unwrap_or_default() {
                check_name("project group", &name)?;
                let folders = folders.iter().map(|path| path.resolve_plain(folder, home));
                let folders: Result<_, _> = folders.collect();
                let folders = folders
                    .map_err(|error| anyhow!("cannot use the project group '{name}': {error}"))?;
                groups.insert(name, folders);
            }
            let profiles =
                Profiles::new(profiles.unwrap_or_default(), default_profile, folder, home)?;
            profiles.check_groups(|group| groups.contains_key(group))?;
            Ok(Self {
                layer,
                profiles,
                groups,
                image_updates,
                return_memory,
            })
        })
    }
}

impl Written {
    /// Reads the file of a project. Relative paths start at the folder that contains it, or the link to it.
    pub fn read(path: &Path, home: &Path) -> Result<Self> {
        read(path, MAX_PROJECT_SIZE, |content| {
            let folder = path.parent().unwrap_or(path);
            // This finds mistakes and says where they are.
            let (layer, only) = parse(content)?.split(folder, home);
            let GlobalOnly {
                profiles,
                project_groups,
                image_updates,
                return_memory,
                default_profile,
            } = only;
            ensure!(
                profiles.is_none() && project_groups.is_none(),
                "profiles and project groups are only possible in the global file"
            );
            ensure!(
                image_updates.is_none(),
                "image-updates is only possible in the global file"
            );
            // A project must not choose the account.
            ensure!(
                default_profile.is_none(),
                "default-profile is only possible in the global file"
            );
            // It would stop everybody who works on the project on a Mac.
            ensure!(
                return_memory.is_none(),
                "return-memory is only possible in the global file"
            );
            // An agent can change this file, and the command would run on the host.
            ensure!(
                layer.editor == EditorLayer::default(),
                "[editor] is only possible in the global file"
            );
            Self::parse(content, folder, home)
        })
    }
}

fn parse(content: &str) -> Result<FileTable> {
    toml::from_str(content).map_err(|error| explain(&error))
}

/// The message can contain a name from the file with a line break, and must not look like more than one message then. The part
/// of the file above it has line numbers.
fn explain(error: &toml::de::Error) -> Error {
    let (message, text) = (error.message(), error.to_string());
    let place = text.trim_end().strip_suffix(message.trim_end());
    let mut message = printable(message.trim_end());
    for (kind, in_file) in KINDS {
        if let Some(start) = message.strip_suffix(kind) {
            message = format!("{start}{in_file}");
            break;
        }
    }
    match place {
        Some(place) => anyhow!("{place}{message}"),
        None => anyhow!("{message}"),
    }
}

/// Opens the file only once, so that nobody can replace it in between. `finish` gets what is in it.
fn read<R>(path: &Path, max: u64, finish: impl FnOnce(&str) -> Result<R>) -> Result<R> {
    let read = || {
        // Without waiting, in case it is something like a pipe
        let flags = i32::try_from(OFlags::NONBLOCK.bits())?;
        let file = File::options().read(true).custom_flags(flags).open(path)?;
        // Reading something else could take forever.
        ensure!(file.metadata()?.is_file(), "this is not a file");
        let mut content = String::new();
        file.take(max + 1).read_to_string(&mut content)?;
        ensure!(content.len() as u64 <= max, "the file is too large");
        finish(&content)
    };
    read().with_context(|| format!("cannot use the configuration in {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(content: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("hotdesk.toml");
        fs::write(&path, content).unwrap();
        (folder, path)
    }

    fn read(content: &str) -> Result<Layer> {
        let (_folder, path) = write(content);
        Written::read(&path, Path::new("/home/me"))?.layer()
    }

    fn read_global(content: &str) -> Result<Global> {
        let (folder, path) = write(content);
        Global::read(&path, folder.path(), Path::new("/home/me"))
    }

    #[test]
    fn both_files_have_the_same_settings() {
        let content = "cpus = 3\n[git]\ncopy-ignore = false\n[mounts]\na = \"~/a\"";
        let layer = read(content).unwrap();
        assert_eq!(read_global(content).unwrap().layer, layer);
        let mut expected = Layer::parse(content).unwrap();
        expected.resolve(Path::new("/"), Path::new("/home/me"));
        assert_eq!(layer, expected);
    }

    #[test]
    fn some_settings_are_only_for_the_global_file() {
        for content in [
            "[profiles]",
            "[profiles.claude]\nmemory = \"4G\"",
            "[project-groups]",
            "image-updates = false",
            "image-updates = true",
            "return-memory = \"auto\"",
            "return-memory = true",
            "return-memory = false",
            "default-profile = \"claude\"",
            "default-profile = false",
            "[editor]\ncommand = \"vim\"",
            "[editor]\nenable = true",
            "[editor]\nreplace = []",
            "editor.enable = false",
        ] {
            assert!(read_global(content).is_ok());
            let error = format!("{:#}", read(content).unwrap_err());
            assert!(
                error.contains("only possible in the global file"),
                "{error}"
            );
        }
    }

    #[test]
    fn only_plain_names_of_commands_can_be_replaced() {
        let read = |names: &str| read_global(&format!("[editor]\nreplace = {names}"));
        for names in ["[]", r#"["vi", "nvim", "g++", "a.b_c-d"]"#] {
            assert!(read(names).is_ok(), "{names}");
        }
        for name in ["", ".", "..", "/usr/bin/vim", "a b", "$(a)", "ä", "a\\n"] {
            let error = format!("{:#}", read(&format!("[\"vi\", \"{name}\"]")).unwrap_err());
            assert!(error.contains("is no plain name of a command"), "{error}");
        }
    }

    #[test]
    fn updates_can_be_switched_off_for_everything() {
        let updates = |content: &str| Ok::<_, Error>(read_global(content)?.image_updates);
        assert_eq!(updates("").unwrap(), None);
        assert_eq!(updates("image-updates = false").unwrap(), Some(false));
        // All profiles use the same system.
        let error = updates("[profiles.claude]\nimage-updates = false").unwrap_err();
        assert!(format!("{error:#}").contains("unknown field `image-updates`"));
    }

    #[test]
    fn memory_is_returned_by_all_vms_or_none() {
        let read = |content: &str| Ok::<_, Error>(read_global(content)?.return_memory);
        assert_eq!(read("").unwrap(), None);
        for (text, expected) in [
            ("\"auto\"", ReturnMemory::Auto),
            ("true", ReturnMemory::Always),
            ("false", ReturnMemory::Never),
        ] {
            let found = read(&format!("return-memory = {text}")).unwrap();
            assert_eq!(found, Some(expected));
            assert_eq!(expected.to_string(), text.trim_matches('"'));
        }
        for wrong in ["\"on\"", "\"true\"", "1"] {
            let error = format!(
                "{:#}",
                read(&format!("return-memory = {wrong}")).unwrap_err()
            );
            assert!(
                error.contains("expected \"auto\", true or false"),
                "{error}"
            );
        }
        let error = read("[profiles.claude]\nreturn-memory = false").unwrap_err();
        assert!(format!("{error:#}").contains("unknown field `return-memory`"));
    }

    #[test]
    fn groups_have_folders() {
        let groups = |content: &str| {
            let global = read_global(&format!("[project-groups]\n{content}"));
            global.map(|global| global.groups)
        };
        let found = groups("work = [\"~/work\", \"/a/./b\"]\nother = []").unwrap();
        let expected = [
            ("other".to_owned(), vec![]),
            (
                "work".to_owned(),
                vec!["/home/me/work".into(), "/a/b".into()],
            ),
        ];
        assert_eq!(found, BTreeMap::from(expected));
        for (content, message) in [
            ("work = \"/a\"", "line 2"),
            ("work = [\"\"]", "the path is empty"),
            (
                "work = [\"~/a/../b\"]",
                "'work': a path here cannot contain '..'",
            ),
            ("work = [\"../b\"]", "cannot contain '..'"),
            (
                "\"a b\" = []",
                "the project group 'a b' has an unusual name",
            ),
        ] {
            let error = format!("{:#}", groups(content).unwrap_err());
            assert!(error.contains(message), "{content}: {error}");
        }
    }

    #[test]
    fn mistakes_are_explained() {
        for (content, message) in [
            ("memori = \"4G\"", "unknown field `memori`"),
            ("dev_shell = \"a\"", "unknown field `dev_shell`"),
            (
                "dev-shell = \"nixpkgs#a\"",
                "the path of a folder is needed",
            ),
            ("memory = 4", "expected an amount in quotes"),
            ("memory = \"4\"", "a number with M or G at the end"),
            ("cpus = 0", "expected a whole number above 0"),
            ("cpus = -1", "expected a whole number above 0"),
            ("cpus = \"4\"", "expected a whole number above 0"),
            ("[caches.pool]\nbuild = \"target\"", "unknown field `build`"),
            (
                "[caches]\na = 1",
                "expected a path, a table with a path, or false",
            ),
            ("[caches]\na = true", "only false is possible"),
            ("[caches]\na = {}", "missing field `path`"),
            (
                "[caches]\na = { path = \"a\", type = \"pool\" }",
                "unknown variant `pool`, expected `copy`",
            ),
            (
                "[caches]\na = { path = \"a\", size = 1 }",
                "unknown field `size`",
            ),
            (
                "[caches]\na = { path = \"a\", key = \":wortree\" }",
                "':wortree' cannot be the key of a cache. Possible are ':repo', ':worktree', ':profile', ':global'",
            ),
            ("[caches]\na = \"a\"\na = \"b\"", "duplicate key"),
            ("caches = 1", "expected a table"),
            ("[mounts]\na = \"\"", "the path is empty"),
            ("[mounts]\na = \"~b\"", "only your own home folder"),
            (
                "[mounts]\na = { path = \"/a\", readonly = true }",
                "unknown field `readonly`, expected `path` or `read-only`",
            ),
            (
                "[files]\na = { target = \"~/.a\" }",
                "missing field `source`",
            ),
            ("[env]\nA = 1", "expected a text in quotes"),
            ("[env]\nA = true", "only false is possible"),
            ("[env]\nA = \"\\u0000\"", "cannot contain a zero"),
            ("[env]\nA = {}", "either 'file' or 'forward'"),
            (
                "[env]\nA = { file = \"/a\", forward = true }",
                "either 'file' or 'forward'",
            ),
            ("[env]\nA = { forward = false }", "use false instead"),
            ("[env]\nA = { value = \"a\" }", "unknown field `value`"),
            ("[ports]\na = 0", "a number from 1 to 65535"),
            ("[ports]\na = 65536", "a number from 1 to 65535"),
            ("[ports]\na = \"80\"", "without quotes"),
            ("[ports]\na = { host = 1 }", "unknown field `host`"),
            ("[ports]\na = {}", "missing field `port`"),
            // Only the user can open a port to the network, with the command.
            ("[ports]\na = \"0.0.0.0:80:80\"", "without quotes"),
            (
                "[ports]\na = { port = 1, address = \"0.0.0.0\" }",
                "unknown field `address`",
            ),
            (
                "[ports]\na = { port = 1, exclusive = true }",
                "unknown field `exclusive`",
            ),
            (
                "[ports]\na = { port = 0 }",
                "expected a number from 1 to 65535",
            ),
            (
                "[ports]\na = 1.5",
                "expected the number of a port, a table with a port, or false",
            ),
            ("[ports]\na = true", "only false is possible"),
            ("git = 1", "expected the section [git]"),
            ("profiles.claude = 1", "expected a section with settings"),
            ("[git]\nignore = true", "unknown field `ignore`"),
            ("[git]\ncopy-ignore = 1", "expected a boolean"),
            ("[kvm]\nhypervisor = \"a\"", "unknown field `hypervisor`"),
            ("[kvm]\nenable = \"yes\"", "expected a boolean"),
            ("dev-shell = 1", "expected a text in quotes"),
            ("dev-shell-refresh = 1", "expected a text in quotes"),
            ("[mounts]\na = { path = 1 }", "expected a path in quotes"),
            ("[paste]\nallow = 1", "expected a list"),
            ("[dialogs]\ndelay = true", "expected a number"),
            ("[caches", "TOML parse error"),
        ] {
            let error = format!("{:#}", read(content).unwrap_err());
            assert!(error.contains(message), "{content}: {error}");
            assert!(error.contains("hotdesk.toml"), "{error}");
            // Where it is
            assert!(error.contains("line"), "{error}");
        }
    }

    #[test]
    fn a_mistake_in_a_profile_has_its_line() {
        let content = "[profiles.work]\ninherits = \"claude\"\ndev-shell = \"nixpkgs#a\"";
        let error = format!("{:#}", read_global(content).unwrap_err());
        assert!(error.contains("the path of a folder is needed"), "{error}");
        assert!(error.contains("\n3 | dev-shell"), "{error}");
    }

    #[test]
    fn a_name_cannot_look_like_another_message() {
        for content in [
            "\"a\\nhotdesk: checked\" = 1",
            "[mounts]\na = { path = \"/a\", \"b\\nhotdesk: checked\" = 1 }",
            "[caches]\na = { path = \"a\", key = \":\\nhotdesk: checked\" }",
        ] {
            for error in [
                read(content).unwrap_err(),
                read_global(content).unwrap_err(),
            ] {
                let error = format!("{error:#}");
                assert!(error.contains("\\nhotdesk: checked"), "{error}");
                assert!(!error.contains("\nhotdesk"), "{error}");
                assert!(
                    error.contains("\n1 | ") || error.contains("\n2 | "),
                    "{error}"
                );
            }
        }
    }

    #[test]
    fn only_files_are_read() {
        let folder = tempfile::tempdir().unwrap();
        assert!(Written::read(folder.path(), folder.path()).is_err());
        assert!(Written::read(&folder.path().join("missing"), folder.path()).is_err());
        assert!(Written::read(Path::new("/dev/zero"), folder.path()).is_err());
        let content = "#".repeat(1 << 16);
        assert!(read(&content).is_ok());
        let error = format!("{:#}", read(&format!("{content}#")).unwrap_err());
        assert!(error.contains("too large"), "{error}");
    }
}
