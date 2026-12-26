//! Rules that make Git work in a VM as the user expects.
//!
//! The user's own configuration stays on the host, because it names programs that only exist
//! there. The VM gets a small one with what matters: who the user is, and what to ignore.

use std::{
    env, fs,
    io::ErrorKind,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use hotdesk_files::open;
use hotdesk_repository::{Answer, Git, Repository};
use hotdesk_rules::{File, Rule};

/// The system's configuration, so that a user's own one in the VM has priority.
const CONFIG: &str = "/etc/gitconfig";
const IGNORE: &str = "/etc/hotdesk/git/ignore";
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

/// More than anybody writes by hand, and still quick to copy
const MAX_IGNORE: u64 = 16 << 20;

/// What the VM gets for Git
#[derive(Debug, Clone, Default)]
pub struct Section {
    pub rules: Vec<Rule>,
    /// What the user may not expect
    pub warning: Option<String>,
}

/// Resolves the links on the way to a file. Fails if an agent could change one of them.
pub type Follow<'a> = &'a dyn Fn(&Path) -> Result<PathBuf>;

/// With `ignore`, the VM gets a copy of the user's global ignore file.
pub fn rules(git: &Git, repositories: &[Repository], ignore: Option<Follow>) -> Result<Section> {
    // Starting Git takes most of the time, so let all of them run at once.
    let ask = |folder: &Path| git.config_in(folder, &["--get-regexp", r"^user\.(name|email)$"]);
    let default = ask(Path::new(NOWHERE))?;
    // Not the project's setting. An agent could have changed it, and get a copy of any file.
    let ignore = ignore
        .map(|follow| {
            let setting = git.config_in(
                Path::new(NOWHERE),
                &["--type=path", "--get", "core.excludesFile"],
            );
            setting.map(|setting| (setting, follow))
        })
        .transpose()?;
    let answers = repositories
        .iter()
        .map(|repository| Ok((repository, ask(&repository.folder)?)))
        .collect::<Result<Vec<_>>>()?;

    let default = Identity::read(default)?;
    let mut rules = Vec::new();
    let mut config = b"[user]\n\tuseConfigOnly = true\n".to_vec();
    config.extend(default.lines());
    // Files in a shared folder can seem to belong to somebody else for a moment.
    config.extend(b"[safe]\n\tdirectory = *\n");
    // Worktrees that the host creates in the meantime look deleted.
    config.extend(b"[gc]\n\tworktreePruneExpire = never\n");
    let mut warning = None;
    if let Some((setting, follow)) = ignore
        && let Some(path) = ignore_file(setting)?
    {
        // The user has not named this file to hotdesk, so it is no reason to refuse the start.
        match follow(&path).and_then(|real| read(&real)) {
            Ok(Some(content)) => {
                config.extend(format!("[core]\n\texcludesFile = {IGNORE}\n").bytes());
                rules.push(file(IGNORE, content));
            }
            Ok(None) => {}
            Err(error) => {
                warning = Some(format!(
                    "the VM does not get your global ignore file for Git: {error:#}"
                ));
            }
        }
    }

    let mut answers = answers
        .into_iter()
        .map(|(repository, answer)| {
            let identity = Identity::read(answer)
                .with_context(|| format!("in {}", repository.folder.display()))?;
            Ok((repository, identity))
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
    Ok(Section { rules, warning })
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
    fn read(answer: Answer) -> Result<Self> {
        Ok(Self::parse(&answer.values()?))
    }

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

/// Where the user's global ignore file would be. It may not exist.
fn ignore_file(setting: Answer) -> Result<Option<PathBuf>> {
    let path = match setting.value()? {
        Some(path) => PathBuf::from(std::ffi::OsString::from_vec(path)),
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
}
