//! Rules that make Git work in a VM as the user expects.
//!
//! The user's own configuration stays on the host, because it names programs that only exist
//! there. The VM gets a small one with what matters: who the user is, and what to ignore.

use std::{
    env,
    ffi::OsStr,
    fs,
    io::ErrorKind,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use hotdesk_files::open;
use hotdesk_repository::{Git, Repository};
use hotdesk_rules::{File, Rule};

/// The system's configuration, so that a user's own one in the VM has priority.
const CONFIG: &str = "/etc/gitconfig";
const IGNORE: &str = "/etc/hotdesk/git/ignore";
/// What programs in the image need, such as Git LFS. Git ignores it if an image does not have this file.
const IMAGE: &str = "/etc/hotdesk/git/image";
const IDENTITY: &str = "/etc/hotdesk/git/identity";

/// Settings that have to win over a repository's own configuration. The keys are on the host.
const FORCED: &[(&str, &str)] = &[
    ("commit.gpgSign", "false"),
    ("tag.gpgSign", "false"),
    ("tag.forceSignAnnotated", "false"),
];

/// Variables that this section needs for itself.
pub const RESERVED: &[&str] = &["GIT_CONFIG*"];

/// A folder that belongs to no repository.
const NOWHERE: &str = "/";

const IDENTITY_SETTINGS: &str = r"^user\.(name|email)$";

/// The setting for the ignore file, and those that can lead to another file with it. Git writes most names in lower
/// case.
const IGNORE_SETTINGS: &str = r"^(core\.excludesfile|include\.path|includeif\..*\.path)$";
const IGNORE_KEY: &str = "core.excludesfile";

/// What Git writes before a file that a setting is from
const FILE: &[u8] = b"file:";

/// More than anybody writes by hand, and still quick to copy
const MAX_IGNORE: u64 = 16 << 20;

/// What the VM gets for Git
#[derive(Debug, Clone, Default)]
pub struct Section {
    pub rules: Vec<Rule>,
    /// What the user may not expect
    pub warnings: Vec<String>,
}

/// What agents can change on the host
pub struct Reach<'a> {
    /// Resolves the links on the way to a file. Fails if an agent could change one of them and get something that it
    /// must not have.
    pub follow: &'a dyn Fn(&Path) -> Result<PathBuf>,
    /// Fails if an agent could change the file itself or a link on the way to it.
    pub check_out_of_reach: &'a dyn Fn(&Path) -> Result<()>,
}

/// With `copy_ignore`, the VM gets a copy of the user's global ignore file.
pub fn rules(
    git: &Git,
    repositories: &[Repository],
    copy_ignore: bool,
    reach: &Reach,
) -> Result<Section> {
    // Starting Git takes most of the time, so let all of them run at once.
    let default = git.config_in(Path::new(NOWHERE), &["--get-regexp", IDENTITY_SETTINGS])?;
    // Not the project's setting. An agent could have changed it, and get a copy of any file.
    let ignore = copy_ignore
        .then(|| {
            let arguments = [
                "--show-origin",
                "--type=path",
                "--get-regexp",
                IGNORE_SETTINGS,
            ];
            git.config_in(Path::new(NOWHERE), &arguments)
        })
        .transpose()?;
    let answers = repositories
        .iter()
        .map(|repository| {
            let arguments = [
                "--show-scope",
                "--show-origin",
                "--get-regexp",
                IDENTITY_SETTINGS,
            ];
            // Not from within the worktree: Git would name some files relative to a folder that an agent can choose.
            Ok((repository, git.config_of(&repository.git_dir, &arguments)?))
        })
        .collect::<Result<Vec<_>>>()?;

    let default = Identity::parse(&default.values()?);
    let mut rules = Vec::new();
    // First, so that everything else has priority
    let mut config = format!("[include]\n\tpath = {IMAGE}\n").into_bytes();
    config.extend(b"[user]\n\tuseConfigOnly = true\n");
    config.extend(default.lines());
    // Files in a shared folder can seem to belong to somebody else for a moment.
    config.extend(b"[safe]\n\tdirectory = *\n");
    // Worktrees that the host creates in the meantime look deleted.
    config.extend(b"[gc]\n\tworktreePruneExpire = never\n");
    let mut warnings = Vec::new();
    if let Some(settings) = ignore {
        // The user has not named this file to hotdesk, so it is no reason to refuse the start.
        match ignore_file(&settings.values()?, reach) {
            Ok(Some(content)) => {
                config.extend(format!("[core]\n\texcludesFile = {IGNORE}\n").bytes());
                rules.push(file(IGNORE, content));
            }
            Ok(None) => {}
            Err(error) => {
                warnings.push(format!(
                    "the VM does not get your global ignore file for Git: {error:#}"
                ));
            }
        }
    }

    let mut answers = answers
        .into_iter()
        .map(|(repository, answer)| {
            let settings = answer
                .values()
                .with_context(|| format!("in {}", repository.folder.display()))?;
            let settings = trusted(&settings, repository, reach, &mut warnings);
            Ok((repository, Identity::parse(&settings)))
        })
        .collect::<Result<Vec<_>>>()?;
    // The last match counts, so inner folders have to come after outer ones.
    answers.sort_by_key(|(repository, _)| &repository.folder);
    for (number, (repository, identity)) in answers.into_iter().enumerate() {
        let path = format!("{IDENTITY}-{number}");
        let folder = repository.folder.as_os_str().as_bytes();
        let git_dir = repository.git_dir.as_os_str().as_bytes();
        // The folder also covers repositories inside it, such as submodules.
        for pattern in [
            [&escape_pattern(folder), b"/".as_slice()].concat(),
            [&escape_pattern(git_dir), b"/".as_slice()].concat(),
            escape_pattern(git_dir),
        ] {
            config.extend(b"[includeIf ");
            config.extend(quote(&[b"gitdir:", pattern.as_slice()].concat()));
            config.extend(format!("]\n\tpath = {path}\n").bytes());
        }
        let content = [b"[user]\n".as_slice(), &identity.lines()].concat();
        rules.push(file(&path, content));
    }
    rules.push(file(CONFIG, config));

    rules.push(variable("GIT_CONFIG_COUNT", &FORCED.len().to_string()));
    for (number, (key, value)) in FORCED.iter().enumerate() {
        rules.push(variable(&format!("GIT_CONFIG_KEY_{number}"), key));
        rules.push(variable(&format!("GIT_CONFIG_VALUE_{number}"), value));
    }
    Ok(Section { rules, warnings })
}

/// The settings that no agent has taken from a file of the user. `settings` has the scope and the file before each. An
/// agent can make the configuration of a repository include any file, or replace it with a link.
///
/// It could also do that and undo it between Git and this check. That is accepted: at most, it gets a name and an
/// address from a file that looks like a configuration of Git.
fn trusted(
    settings: &[Vec<u8>],
    repository: &Repository,
    reach: &Reach,
    warnings: &mut Vec<String>,
) -> Vec<Vec<u8>> {
    let folders = [
        &repository.folder,
        &repository.git_dir,
        &repository.common_dir,
    ];
    let check = |origin: &[u8]| {
        let file = Path::new(OsStr::from_bytes(
            origin.strip_prefix(FILE).unwrap_or(origin),
        ));
        ensure!(file.is_absolute(), "nobody knows where it is");
        let real = (reach.follow)(file)?;
        ensure!(
            folders.iter().any(|folder| real.starts_with(folder)),
            "it does not belong to the repository, and an agent could have included it"
        );
        Ok(())
    };
    let mut found = Vec::new();
    for entry in settings.chunks(3) {
        let [scope, origin, setting] = entry else {
            continue;
        };
        // Everything else is from the user, also if it only applies to this repository.
        let is_of_user = matches!(scope.as_slice(), b"system" | b"global" | b"command");
        match if is_of_user { Ok(()) } else { check(origin) } {
            Ok(()) => found.push(setting.clone()),
            Err(error) => {
                let origin = origin.strip_prefix(FILE).unwrap_or(origin);
                let warning = format!(
                    "commits in {} do not get the name or e-mail address from {}: {error:#}",
                    repository.folder.display(),
                    Path::new(OsStr::from_bytes(origin)).display()
                );
                // A file can have both.
                if !warnings.contains(&warning) {
                    warnings.push(warning);
                }
            }
        }
    }
    found
}

fn file(target: &str, content: Vec<u8>) -> Rule {
    Rule::File(File::new(target, content))
}

fn variable(name: &str, value: &str) -> Rule {
    Rule::Variable(name.to_owned(), value.into())
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Identity {
    name: Option<Vec<u8>>,
    email: Option<Vec<u8>>,
}

impl Identity {
    /// Each entry is a key and a value with a line break in between. The last ones count.
    fn parse(entries: &[Vec<u8>]) -> Self {
        let mut identity = Self::default();
        for entry in entries {
            if let Some(name) = entry.strip_prefix(b"user.name\n") {
                identity.name = Some(name.to_owned());
            } else if let Some(email) = entry.strip_prefix(b"user.email\n") {
                identity.email = Some(email.to_owned());
            }
        }
        identity
    }

    /// Something that is missing stays missing, and Git refuses to commit.
    fn lines(&self) -> Vec<u8> {
        let mut lines = Vec::new();
        for (key, value) in [("name", &self.name), ("email", &self.email)] {
            if let Some(value) = value {
                lines.extend(format!("\t{key} = ").bytes());
                lines.extend(quote(value));
                lines.push(b'\n');
            }
        }
        lines
    }
}

/// The content of the user's global ignore file, if there is one. `settings` are those of [`IGNORE_SETTINGS`], each
/// with the file that it is from.
fn ignore_file(settings: &[Vec<u8>], reach: &Reach) -> Result<Option<Vec<u8>>> {
    let (origins, settings): (Vec<_>, Vec<_>) = settings
        .chunks(2)
        .filter_map(|pair| Some((pair.first()?, pair.get(1)?)))
        .unzip();
    let prefix = [IGNORE_KEY.as_bytes(), b"\n"].concat();
    let named = settings
        .iter()
        .rev()
        .find_map(|setting| setting.strip_prefix(prefix.as_slice()));
    if named.is_some() {
        // An agent that can change one of them could name any file. This includes files that are only on the way to the
        // setting. The rest are variables and options, which no agent can change.
        for origin in origins
            .iter()
            .filter_map(|origin| origin.strip_prefix(FILE))
        {
            let origin = Path::new(NOWHERE).join(OsStr::from_bytes(origin));
            (reach.check_out_of_reach)(&origin)
                .with_context(|| format!("{} can name any file", origin.display()))?;
        }
    }
    match ignore_path(named)? {
        Some(path) => read(&(reach.follow)(&path)?),
        None => Ok(None),
    }
}

/// Where the user's global ignore file would be. It may not exist.
fn ignore_path(named: Option<&[u8]>) -> Result<Option<PathBuf>> {
    let path = match named {
        Some(path) => PathBuf::from(OsStr::from_bytes(path)),
        // Git's default
        None => match env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()) {
            Some(folder) => PathBuf::from(folder).join("git/ignore"),
            None => match env::home_dir() {
                Some(home) => home.join(".config/git/ignore"),
                None => return Ok(None),
            },
        },
    };
    // An empty setting means that there is none.
    if path.as_os_str().is_empty() {
        return Ok(None);
    }
    let path = std::path::absolute(&path);
    path.map(Some)
        .context("cannot find your global ignore file")
}

/// The content of a file, if there is one. Links on the way were resolved, and another one can only be there because
/// somebody has replaced something since then.
fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        // Reading something else could take forever.
        Ok(metadata) if metadata.is_file() => open(path, MAX_IGNORE)
            .and_then(hotdesk_files::Opened::read)
            .map(Some)
            .with_context(|| format!("cannot read {}", path.display())),
        Ok(_) => Ok(None),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(None)
        }
        Err(error) => Err(error).with_context(|| format!("cannot read {}", path.display())),
    }
}

/// Quotes a value or the name of a section for Git's configuration.
fn quote(text: &[u8]) -> Vec<u8> {
    let mut result = vec![b'"'];
    for byte in text {
        match byte {
            b'"' | b'\\' => result.extend([b'\\', *byte]),
            b'\n' => result.extend(b"\\n"),
            _ => result.push(*byte),
        }
    }
    result.push(b'"');
    result
}

/// Makes a path match only itself.
fn escape_pattern(path: &[u8]) -> Vec<u8> {
    let mut result = Vec::new();
    for byte in path {
        match byte {
            b'*' | b'?' | b'[' | b']' | b'\\' => result.extend([b'\\', *byte]),
            // The name of a section cannot contain a line break.
            b'\n' => result.push(b'?'),
            _ => result.push(*byte),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_identity_counts() {
        let entries = [
            b"user.name\nFirst".to_vec(),
            b"user.email\na@example.com".to_vec(),
            b"user.name\nSecond \"x\" \\ \nline".to_vec(),
            // Without a value
            b"user.email".to_vec(),
        ];
        let lines = Identity::parse(&entries).lines();
        assert_eq!(
            String::from_utf8(lines).unwrap(),
            "\tname = \"Second \\\"x\\\" \\\\ \\nline\"\n\temail = \"a@example.com\"\n"
        );
        assert_eq!(Identity::parse(&[]).lines(), b"");
    }

    #[test]
    fn a_path_only_matches_itself() {
        assert_eq!(escape_pattern(b"/a b/[*]?\\\n"), b"/a b/\\[\\*\\]\\?\\\\?");
    }

    #[test]
    fn the_ignore_file_is_where_the_links_lead() {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        let path = |name: &str| root.join(name);
        fs::write(path("real"), "content").unwrap();
        fs::create_dir(path("folder")).unwrap();
        let ignore = |name: &str, real: Option<&str>| {
            let setting = [b"core.excludesfile\n", path(name).as_os_str().as_bytes()].concat();
            let reach = Reach {
                follow: &|asked| {
                    assert_eq!(asked, path(name));
                    real.map(path).context("an agent can change it")
                },
                check_out_of_reach: &|_| Ok(()),
            };
            ignore_file(&[b"file:/config".to_vec(), setting], &reach)
        };
        let content = Some(b"content".to_vec());
        assert_eq!(ignore("real", Some("real")).unwrap(), content);
        assert_eq!(ignore("link", Some("real")).unwrap(), content);
        assert_eq!(ignore("missing", Some("missing")).unwrap(), None);
        assert_eq!(ignore("folder", Some("folder")).unwrap(), None);
        assert!(ignore("real", None).is_err());
    }
}

/// Runs the real Git, because these tests are about the files that it names for a setting. All files are temporary, and
/// the user's own configuration is not read. Needs `git`.
#[cfg(test)]
mod integration {
    use super::*;
    use std::{os::unix::fs::symlink, process::Command};

    /// An agent can change everything in these folders.
    const WITHIN_REACH: [&str; 3] = ["main", "tree", "state"];

    /// A user with a home folder and nothing else
    struct Host {
        root: PathBuf,
    }

    impl Host {
        /// Runs the rest of `test` for this user. Git gets its environment from hotdesk, which is this process. So the
        /// test starts itself again with another environment, and only that second process calls `run`.
        fn run(test: &str, variables: &[(&str, &str)], run: impl FnOnce(&Self)) {
            const IS_SECOND: &str = "HOTDESK_TEST_IS_SECOND";
            if env::var_os(IS_SECOND).is_some() {
                let root = env::home_dir().unwrap();
                return run(&Self { root });
            }
            let folder = tempfile::tempdir().unwrap();
            let output = Command::new(env::current_exe().unwrap())
                .args(["--exact", &format!("integration::{test}")])
                .env_clear()
                .env("PATH", env::var_os("PATH").unwrap())
                .env("HOME", fs::canonicalize(folder.path()).unwrap())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env(IS_SECOND, "1")
                .envs(variables.iter().copied())
                .output()
                .unwrap();
            let report = String::from_utf8_lossy(&output.stdout);
            // With a wrong name, no test would run.
            let is_passed = output.status.success() && report.contains("1 passed");
            assert!(
                is_passed,
                "{report}{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }

        fn path(&self, path: &str) -> PathBuf {
            self.root.join(path)
        }

        fn write(&self, path: &str, content: &str) {
            let path = self.path(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }

        /// The user's own configuration
        fn configure(&self, content: &str) {
            // Otherwise, Git can still change a repository some time after a commit.
            let quiet = "[maintenance]\n\tauto = false\n[gc]\n\tauto = 0\n";
            self.write(".gitconfig", &format!("{quiet}{content}"));
        }

        fn repository(&self, name: &str) -> PathBuf {
            let folder = self.path(name);
            fs::create_dir(&folder).unwrap();
            change(&folder, &["init", "-q"]);
            change(&folder, &["commit", "-q", "--allow-empty", "-m", "first"]);
            folder
        }

        fn worktree(&self, repository: &Path, name: &str) -> PathBuf {
            let folder = self.path(name);
            let path = folder.to_str().unwrap();
            change(repository, &["worktree", "add", "-q", path]);
            folder
        }
    }

    fn section(repositories: &[Repository], copy_ignore: bool, reach: &Reach) -> Section {
        rules(&Git::new("git".into()), repositories, copy_ignore, reach).unwrap()
    }

    /// What the VM gets as this file
    fn content<'a>(section: &'a Section, path: &str) -> Option<&'a [u8]> {
        section.rules.iter().find_map(|rule| match rule {
            Rule::File(file) if file.target == Path::new(path) => Some(file.content.as_slice()),
            _ => None,
        })
    }

    /// Changes something in a folder.
    fn change(folder: &Path, arguments: &[&str]) {
        let mut git = Command::new("git");
        let output = git.arg("-C").arg(folder).args(arguments).output().unwrap();
        assert!(output.status.success(), "{arguments:?}: {output:?}");
    }

    fn include(path: &Path) -> String {
        format!("[include]\n\tpath = \"{}\"\n", path.display())
    }

    /// It could name any file in a configuration that it can write to, without any link.
    #[test]
    fn an_agent_cannot_name_the_ignore_file() {
        Host::run("an_agent_cannot_name_the_ignore_file", &[], |host| {
            host.write("own/private", "secret");
            let names = "[core]\n\texcludesFile = ~/own/private\n";
            for folder in WITHIN_REACH.iter().chain(&["own"]) {
                host.write(&format!("{folder}/config"), names);
                host.write(&format!("{folder}/way"), &include(&host.path("own/config")));
                host.write(&format!("{folder}/unrelated"), "[alias]\n\tx = y\n");
            }
            symlink(host.path("main/config"), host.path("own/link")).unwrap();
            // Like those of Home Manager
            symlink(host.path("own/config"), host.path("own/to-own")).unwrap();

            let to = |path: &str| include(&host.path(path));
            let condition = to("main/config").replace("[include]", "[includeIf \"gitdir:**/\"]");
            let mut cases = vec![
                (names.to_owned(), true),
                (to("own/config"), true),
                (include(Path::new("own/way")), true),
                (to("own/to-own"), true),
                (to("own/link"), false),
                // Does not apply to the setting of the user, whatever is in it
                (format!("{names}{condition}"), true),
                // The last one counts, but an agent could change that.
                (format!("{}{names}", to("main/config")), false),
            ];
            for folder in WITHIN_REACH {
                let unrelated = to(&format!("{folder}/unrelated"));
                cases.extend([
                    (to(&format!("{folder}/config")), false),
                    (to(&format!("{folder}/way")), false),
                    (format!("{names}{unrelated}"), true),
                ]);
            }
            for (text, is_copied) in cases {
                host.configure(&text);
                check_ignore_file(host, is_copied, &text);
            }
            fs::remove_file(host.path(".gitconfig")).unwrap();
            symlink("main/config", host.path(".gitconfig")).unwrap();
            check_ignore_file(host, false, "the file itself");
        });
    }

    #[test]
    fn a_variable_can_name_the_ignore_file() {
        let variables = [
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "core.excludesFile"),
            ("GIT_CONFIG_VALUE_0", "~/own/private"),
        ];
        Host::run("a_variable_can_name_the_ignore_file", &variables, |host| {
            host.write("own/private", "secret");
            check_ignore_file(host, true, "a variable");
        });
    }

    fn check_ignore_file(host: &Host, is_copied: bool, case: &str) {
        let reach = Reach {
            follow: &|path| Ok(fs::canonicalize(path)?),
            check_out_of_reach: &|path| {
                let real = fs::canonicalize(path)?;
                let is_within = |folder: &&str| real.starts_with(host.path(folder));
                ensure!(!WITHIN_REACH.iter().any(is_within), "it is within reach");
                Ok(())
            },
        };
        let section = section(&[], true, &reach);
        let expected = is_copied.then_some(b"secret".as_slice());
        assert_eq!(content(&section, IGNORE), expected, "{case}");
        let warnings = section.warnings;
        assert_eq!(
            warnings.len(),
            usize::from(!is_copied),
            "{case}: {warnings:?}"
        );
        let is_expected = |warning: &String| warning.contains("can name any file");
        assert!(warnings.iter().all(is_expected), "{case}: {warnings:?}");
    }

    /// Otherwise, the next VM would get a name from any file that looks like a configuration.
    #[test]
    fn an_agent_cannot_choose_who_the_user_is() {
        Host::run("an_agent_cannot_choose_who_the_user_is", &[], |host| {
            for name in ["private", "work"] {
                let file = format!("own/{name}");
                host.write(&file, &format!("[user]\n\tname = {name}\n"));
            }
            let condition = include(&host.path("own/work"));
            let condition = condition.replace("[include]", "[includeIf \"gitdir:**/work/**\"]");
            let user = "[user]\n\tname = Global\n\temail = global@example.com\n";
            host.configure(&format!("{user}{condition}"));
            let private = host.path("own/private");
            let private = private.to_str().unwrap();

            let reach = Reach {
                follow: &|path| Ok(fs::canonicalize(path)?),
                check_out_of_reach: &|_| Ok(()),
            };
            let check = |folder: &Path, name: &str, is_refused: bool| {
                let repository = Repository::open(folder).unwrap().unwrap();
                let section = section(&[repository], false, &reach);
                let expected =
                    format!("[user]\n\tname = \"{name}\"\n\temail = \"global@example.com\"\n");
                let found = content(&section, &format!("{IDENTITY}-0")).unwrap();
                assert_eq!(
                    String::from_utf8_lossy(found),
                    expected,
                    "{}",
                    folder.display()
                );
                let warnings = section.warnings;
                assert_eq!(warnings.len(), usize::from(is_refused), "{warnings:?}");
            };
            let config = |folder: &Path, arguments: &[&str]| {
                change(folder, &[&["config"], arguments].concat());
            };
            let include =
                |folder: &Path, path: &str| config(folder, &["--add", "include.path", path]);
            let link = |target: &str, link: PathBuf| {
                symlink(target, link).unwrap();
            };

            let folder = host.repository("include");
            include(&folder, private);
            check(&folder, "Global", true);

            let folder = host.repository("link");
            link(private, folder.join("link"));
            include(&folder, "../link");
            check(&folder, "Global", true);

            let folder = host.repository("file");
            fs::remove_file(folder.join(".git/config")).unwrap();
            link(private, folder.join(".git/config"));
            check(&folder, "Global", true);

            // Paths relative to the worktree would look as if they were in the project.
            let folder = host.repository("moved");
            config(&folder, &["core.worktree", host.root.to_str().unwrap()]);
            include(&folder, "../../own/private");
            fs::create_dir(folder.join("own")).unwrap();
            fs::write(folder.join("own/private"), "").unwrap();
            check(&folder, "Global", true);

            // The user's own condition
            let work = host.repository("work");
            check(&work, "work", false);
            check(&host.worktree(&work, "work-tree"), "work", false);
            include(&work, private);
            check(&work, "work", true);

            // In the repository
            let main = host.repository("main");
            let tree = host.worktree(&main, "tree");
            fs::write(main.join("names"), "[user]\n\tname = project\n").unwrap();
            include(&main, "../names");
            check(&main, "project", false);
            config(&main, &["user.name", "last"]);
            include(&main, private);
            check(&main, "last", true);
            config(&main, &["--unset-all", "include.path"]);
            check(&tree, "last", false);
            config(&main, &["extensions.worktreeConfig", "true"]);
            config(&tree, &["--worktree", "user.name", "tree"]);
            check(&tree, "tree", false);
            check(&main, "last", false);
        });
    }
}
