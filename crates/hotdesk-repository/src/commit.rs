use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
};

use anyhow::{Context, Result, bail, ensure};

use crate::{Git, Repository, git::run};

/// So much memory Git may ask for at once, in bytes. More than any real commit, folder or configuration needs. Files
/// that are larger than the threshold below do not need it.
const MAX_MEMORY: u32 = 1 << 30;

/// More than there are in the largest repositories that could have a flake. A small one can claim to have endlessly
/// many, and much more content than it stores.
const MAX_FILES: usize = 1_000_000;
const MAX_CONTENT: u64 = 8 << 30;

/// How [`Git`] finds the objects of a repository, and nothing else of it that could lead elsewhere.
///
/// An agent may have changed all of this. The commands that run here neither look at the files of the project nor at its
/// attributes, so they run no filters. They have no hooks, replace no objects and download nothing.
#[derive(Debug, Clone)]
pub struct Commit {
    git: Git,
    git_dir: PathBuf,
    common_dir: PathBuf,
    max_memory: u32,
    /// The full hash
    pub id: String,
}

/// Something in a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: Vec<u8>,
    pub kind: Kind,
    /// The hash of its content
    pub id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File {
        is_executable: bool,
    },
    Link,
    /// The commit only has a reference to another repository.
    Submodule,
}

/// Which commit to look for. A reference is a branch, a tag, or what comes after `refs/`, or all of it. The caller has
/// made sure that it is a plain name.
#[derive(Debug, Clone, Copy)]
pub enum Version<'a> {
    Reference(&'a str),
    Hash(&'a str),
}

impl Commit {
    /// Finds a commit. Only what is in the repository itself counts, so an agent cannot get a VM to see another one.
    pub fn find(git: &Git, repository: &Repository, version: Version) -> Result<Self> {
        Self::find_with(git, repository, version, MAX_MEMORY)
    }

    fn find_with(
        git: &Git,
        repository: &Repository,
        version: Version,
        max_memory: u32,
    ) -> Result<Self> {
        let folder = repository.folder.display();
        ensure!(
            repository.is_confirmed(git)?,
            "{folder} refers to a Git folder that does not refer back, so its commits are not used"
        );
        let mut commit = Self {
            git: git.clone(),
            git_dir: repository.git_dir.clone(),
            common_dir: repository.common_dir.clone(),
            max_memory,
            id: String::new(),
        };
        // Reading checks this again, but here, nothing has begun yet.
        commit.check_objects()?;
        let hash = match version {
            Version::Hash(hash) => hash.to_owned(),
            Version::Reference(name) => commit.resolve(name)?.with_context(|| {
                format!(
                    "there is no branch, tag or other reference '{name}' in {folder}. hotdesk does not download it"
                )
            })?,
        };
        // A tag can have an object of its own.
        let arguments = ["rev-parse", "--verify", "--quiet", "--end-of-options"];
        commit.id = commit
            .ask(&arguments, &format!("{hash}^{{commit}}"))?
            // Git takes a hash of another length for a name, or for the start of a longer one.
            .filter(|id| id.len() == hash.len())
            .with_context(|| {
                format!("the commit {hash} is not in {folder}. hotdesk does not download it")
            })?;
        Ok(commit)
    }

    /// Looks in the same places as Git, in the same order.
    fn resolve(&self, name: &str) -> Result<Option<String>> {
        let is_full = name == "HEAD" || name.starts_with("refs/");
        let full = is_full.then(|| name.to_owned());
        let places = ["refs/", "refs/tags/", "refs/heads/", "refs/remotes/"];
        for name in full
            .into_iter()
            .chain(places.map(|place| format!("{place}{name}")))
        {
            // Unlike other commands, it takes nothing but the full name of a reference.
            let found = self.ask(&["show-ref", "--verify", "--hash", "--"], &name)?;
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }

    /// One line, or nothing if Git does not find it.
    fn ask(&self, arguments: &[&str], name: &str) -> Result<Option<String>> {
        match run(self.command(arguments).arg(name))?.output()? {
            Ok(output) => Ok(Some(String::from_utf8_lossy(&output).trim_end().to_owned())),
            Err(reason) if reason.is_empty() || reason.ends_with("not a valid ref") => Ok(None),
            Err(reason) => bail!(
                "Git cannot read '{name}': {reason}. hotdesk does not download what is missing"
            ),
        }
    }

    /// Everything in the commit except for folders.
    pub fn entries(&self) -> Result<Vec<Entry>> {
        let arguments = ["ls-tree", "-r", "-z", "--full-tree"];
        let answer = run(self.command(&arguments).arg(&self.id))?;
        match answer.output()? {
            Ok(output) => entries(&output, MAX_FILES),
            Err(reason) => bail!("cannot list the files of the commit {}: {reason}", self.id),
        }
    }

    /// Reads the content of these objects one after the other. `read` gets the position in the list and the content, and
    /// does not have to read all of it.
    pub fn read(
        &self,
        ids: &[&str],
        read: &mut dyn FnMut(usize, &mut dyn Read) -> Result<()>,
    ) -> Result<()> {
        self.check_objects()?;
        let mut command = self.command(&["cat-file", "--batch", "--buffer"]);
        let mut git = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("cannot run {}", command.get_program().display()))?;
        let (stdin, stdout) = (git.stdin.take(), git.stdout.take());
        let request: String = ids.iter().flat_map(|id| [*id, "\n"]).collect();
        // Git answers while it still reads.
        let writer = thread::spawn(move || {
            // Fails if Git ends, which the other side notices.
            let _ = stdin.map(|mut pipe| pipe.write_all(request.as_bytes()));
        });
        let result = stdout
            .context("Git has no output")
            .and_then(|stdout| read_objects(BufReader::new(stdout), ids, MAX_CONTENT, read));
        // It has ended, or nobody needs the rest.
        let _ = git.kill();
        let _ = git.wait();
        let _ = writer.join();
        result?;
        // If somebody has put a link there in the meantime, nothing of this may be used.
        self.check_objects()
    }

    /// Git would also read objects of other repositories, which a VM may not be allowed to see.
    fn check_objects(&self) -> Result<()> {
        for folder in [&self.git_dir, &self.common_dir] {
            ensure!(
                fs::canonicalize(folder).is_ok_and(|real| real == *folder),
                "{} is changing at the moment",
                folder.display()
            );
        }
        let objects = self.common_dir.join("objects");
        ensure!(
            fs::symlink_metadata(&objects).is_ok_and(|metadata| metadata.is_dir()),
            "{} is no folder",
            objects.display()
        );
        let alternates = objects.join("info/alternates");
        ensure!(
            fs::symlink_metadata(&alternates).is_err(),
            "commits are not used from a repository that borrows objects from another one, as {} says. In a clone with \
             '--shared' or '--reference', 'git repack -a -d' and deleting this file change that",
            alternates.display()
        );
        let mut folders = vec![objects];
        while let Some(folder) = folders.pop() {
            let context = || format!("cannot read {}", folder.display());
            for entry in fs::read_dir(&folder).with_context(context)? {
                let entry = entry.with_context(context)?;
                let kind = entry.file_type().with_context(context)?;
                if kind.is_dir() {
                    folders.push(entry.path());
                } else if !kind.is_file() {
                    bail!(
                        "{} is no usual file, so the commits of this repository are not used",
                        entry.path().display()
                    );
                }
            }
        }
        Ok(())
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = self.git.command();
        command
            .arg("--no-replace-objects")
            // It can name packs in other folders.
            .args(["-c", "core.multiPackIndex=false"])
            // Larger files do not have to fit into memory.
            .args(["-c", "core.bigFileThreshold=16m"])
            .args(["-C", "/"])
            .args(arguments)
            .env("GIT_DIR", &self.git_dir)
            // Otherwise, files in the Git folder could name other places.
            .env("GIT_COMMON_DIR", &self.common_dir)
            // No way to download something is allowed, whatever the configuration says.
            .env("GIT_ALLOW_PROTOCOL", "")
            // A small repository can have links to endless files, or claim to contain something huge. Git does not document
            // this variable, so a test makes sure that it still works.
            .env("GIT_ALLOC_LIMIT", self.max_memory.to_string())
            // Its messages are compared.
            .env("LC_ALL", "C");
        command
    }
}

/// Each one ends with a zero.
fn entries(output: &[u8], max: usize) -> Result<Vec<Entry>> {
    let lines = || {
        output
            .split(|byte| *byte == 0)
            .filter(|line| !line.is_empty())
    };
    ensure!(
        lines().count() <= max,
        "the commit has more than {max} files"
    );
    lines().map(entry).collect()
}

/// `MODE TYPE HASH<tab>PATH`
fn entry(line: &[u8]) -> Result<Entry> {
    let mut halves = line.splitn(2, |byte| *byte == b'\t');
    let info = String::from_utf8_lossy(halves.next().unwrap_or_default());
    let path = halves.next().unwrap_or_default().to_owned();
    let [mode, _, id] = info.split(' ').collect::<Vec<_>>()[..] else {
        bail!("Git has described a file in an unknown way: {info}");
    };
    let kind = match mode {
        "120000" => Kind::Link,
        "160000" => Kind::Submodule,
        mode => Kind::File {
            is_executable: mode == "100755",
        },
    };
    Ok(Entry {
        path,
        kind,
        id: id.to_owned(),
    })
}

/// Each object comes as `HASH TYPE SIZE<newline>CONTENT<newline>`.
fn read_objects(
    mut output: impl BufRead,
    ids: &[&str],
    max: u64,
    read: &mut dyn FnMut(usize, &mut dyn Read) -> Result<()>,
) -> Result<()> {
    const LONGEST: u64 = 200;
    let mut left = max;
    for (number, id) in ids.iter().enumerate() {
        let mut line = String::new();
        (&mut output).take(LONGEST).read_line(&mut line)?;
        let size = match line.trim_end().split(' ').collect::<Vec<_>>()[..] {
            [found, "blob", size] if found == *id => size.parse::<u64>().ok(),
            _ => None,
        };
        let size = size.with_context(|| {
            format!("the object {id} is not in the repository. hotdesk does not download it")
        })?;
        left = left
            .checked_sub(size)
            .with_context(|| format!("the files of the commit have more than {max} bytes"))?;
        let mut content = (&mut output).take(size);
        read(number, &mut content)?;
        std::io::copy(&mut content, &mut std::io::sink())?;
        ensure!(
            content.limit() == 0,
            "Git has not given all of the object {id}"
        );
        let mut end = [0];
        output.read_exact(&mut end)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_complete_objects_are_read() {
        let read = |output: &str| {
            let mut found = Vec::new();
            read_objects(
                output.as_bytes(),
                &["a1", "b2"],
                8,
                &mut |number, content| {
                    let mut text = String::new();
                    // Not all of the first one
                    content.take(4).read_to_string(&mut text)?;
                    found.push(format!("{number}{text}"));
                    Ok(())
                },
            )
            .map(|()| found)
        };
        assert_eq!(
            read("a1 blob 5\n1\n345\nb2 blob 0\n\n").unwrap(),
            ["01\n34", "1"]
        );
        for wrong in [
            "",
            "a1 missing\n",
            "a1 tree 1\n1\n",
            "b2 blob 1\n1\n",
            "a1 blob 1\n1\nb2 missing\n",
            "a1 blob 1\n1\nb2 blob 5\n12",
            // Together too much
            "a1 blob 5\n12345\nb2 blob 4\n1234\n",
        ] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_commit_cannot_have_endlessly_many_files() {
        let output = b"100644 blob a1\ta\x00100644 blob a1\tb\0";
        assert_eq!(entries(output, 2).unwrap().len(), 2);
        assert!(entries(output, 1).is_err());
        assert_eq!(entries(b"", 1).unwrap(), []);
    }

    #[test]
    fn a_line_of_git_is_understood() {
        let kind = |mode: &str| entry(format!("{mode} x a1\ta\tb").as_bytes()).unwrap();
        let file = kind("100644");
        assert_eq!(
            (file.path.as_slice(), file.id.as_str()),
            (&b"a\tb"[..], "a1")
        );
        assert_eq!(
            file.kind,
            Kind::File {
                is_executable: false
            }
        );
        assert_eq!(
            kind("100755").kind,
            Kind::File {
                is_executable: true
            }
        );
        assert_eq!(kind("120000").kind, Kind::Link);
        assert_eq!(kind("160000").kind, Kind::Submodule);
        assert!(entry(b"nonsense").is_err());
    }
}

/// These run Git on repositories in temporary folders.
#[cfg(test)]
mod integration {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::TempDir;

    struct Fixture {
        _folder: TempDir,
        root: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let root = fs::canonicalize(folder.path()).unwrap();
            let fixture = Self {
                _folder: folder,
                root,
            };
            fixture.repository("main");
            fixture
        }

        /// A repository with one commit.
        fn repository(&self, name: &str) {
            fs::create_dir(self.root.join(name)).unwrap();
            self.git(name, &["init", "-q", "-b", "main"]);
            self.commit(name, &format!("{name} first"));
        }

        fn commit(&self, name: &str, content: &str) -> String {
            fs::write(self.root.join(name).join("file"), content).unwrap();
            self.git(name, &["add", "."]);
            self.git(name, &["commit", "-q", "-m", "commit"]);
            self.git(name, &["rev-parse", "HEAD"])
        }

        fn git(&self, name: &str, arguments: &[&str]) -> String {
            let output = Command::new("git")
                .args(["-c", "user.name=a", "-c", "user.email=a@localhost"])
                .args(arguments)
                .current_dir(self.root.join(name))
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                // The same hashes each time
                .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
                .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        }

        fn find(&self, name: &str, version: Version) -> Result<Commit> {
            let repository = Repository::open(&self.root.join(name)).unwrap().unwrap();
            Commit::find(&Git::new("git".into()), &repository, version)
        }

        /// The content of all files.
        fn read(&self, name: &str, version: Version) -> Result<String> {
            let commit = self.find(name, version)?;
            let entries = commit.entries()?;
            let ids: Vec<_> = entries.iter().map(|entry| entry.id.as_str()).collect();
            let mut text = String::new();
            commit.read(&ids, &mut |_, content| {
                content.read_to_string(&mut text)?;
                Ok(())
            })?;
            Ok(text)
        }

        fn error(&self, version: Version) -> String {
            format!("{:#}", self.read("main", version).unwrap_err())
        }
    }

    #[test]
    fn references_are_found_like_in_git() {
        let fixture = Fixture::new();
        let first = fixture.git("main", &["rev-parse", "HEAD"]);
        fixture.git("main", &["branch", "both"]);
        fixture.git("main", &["tag", "-a", "-m", "tag", "v1"]);
        fixture.git("main", &["update-ref", "refs/remotes/origin/up", &first]);
        fixture.git("main", &["pack-refs", "--all"]);
        let second = fixture.commit("main", "second");
        fixture.git("main", &["tag", "both"]);
        fs::write(fixture.root.join("main/file"), "not committed").unwrap();
        fixture.git(
            "main",
            &["worktree", "add", "-q", "--detach", "../tree", "v1"],
        );
        for (name, content) in [
            ("main", "second"),
            ("HEAD", "second"),
            ("refs/heads/main", "second"),
            ("heads/main", "second"),
            ("both", "second"),
            ("refs/heads/both", "main first"),
            ("v1", "main first"),
            ("origin/up", "main first"),
        ] {
            let found = fixture.read("main", Version::Reference(name)).unwrap();
            assert_eq!(found, content, "{name}");
        }
        let read = |name: &str, version| fixture.read(name, version).unwrap();
        assert_eq!(read("main", Version::Hash(&first)), "main first");
        assert_eq!(read("tree", Version::Reference("HEAD")), "main first");
        assert_eq!(read("tree", Version::Hash(&second)), "second");

        let short = first.get(..10).unwrap();
        let described = format!("v1-0-g{short}");
        for name in ["missing", short, &first, &described, "--all", "main~1"] {
            let error = fixture.error(Version::Reference(name));
            assert!(error.contains("does not download"), "{name}: {error}");
        }
        // For Git, the last one is the name of a branch.
        let long = "a".repeat(64);
        fixture.git("main", &["branch", &long]);
        for hash in ["0".repeat(40), long] {
            let error = fixture.error(Version::Hash(&hash));
            assert!(error.contains("does not download"), "{hash}: {error}");
        }
    }

    #[test]
    fn nothing_in_a_repository_runs_a_program() {
        let fixture = Fixture::new();
        let mark = fixture.root.join("mark");
        let run = format!("touch {}; cat", mark.display());
        let folder = fixture.root.join("main");
        fs::write(
            folder.join(".gitattributes"),
            "* filter=evil diff=evil text eol=crlf ident export-subst\n",
        )
        .unwrap();
        let first = fixture.commit("main", "$Id$ $Format:%H$\n");
        let blob = fixture.git("main", &["rev-parse", "HEAD:file"]);
        let ext = format!("ext::sh -c touch% {}", mark.display());
        let other = fixture.commit("main", "other");
        fixture.git("main", &["replace", &first, &other]);
        for (key, value) in [
            ("filter.evil.smudge", run.as_str()),
            ("filter.evil.clean", &run),
            ("filter.evil.process", &run),
            ("filter.evil.required", "true"),
            ("diff.evil.textconv", &run),
            ("core.fsmonitor", &run),
            ("core.pager", &run),
            ("core.sshCommand", &run),
            ("core.alternateRefsCommand", &run),
            ("credential.helper", &run),
            ("alias.cat-file", &format!("!{run}")),
            ("alias.ls-tree", &format!("!{run}")),
            ("core.worktree", "/"),
            ("protocol.allow", "always"),
            ("protocol.ext.allow", "always"),
            ("remote.evil.url", &ext),
            ("remote.evil.promisor", "true"),
            ("remote.evil.partialclonefilter", "blob:none"),
            ("extensions.partialClone", "evil"),
            ("core.repositoryFormatVersion", "1"),
        ] {
            fixture.git("main", &["config", key, value]);
        }
        let hooks = folder.join(".git/hooks");
        fs::create_dir_all(&hooks).unwrap();
        for hook in [
            "post-checkout",
            "reference-transaction",
            "post-index-change",
        ] {
            fs::write(hooks.join(hook), format!("#!/bin/sh\n{run}\n")).unwrap();
        }
        // Git itself did run some of this above.
        let _ = fs::remove_file(&mark);

        // The content is as in the commit, without any conversion or replacement.
        let content = fixture.read("main", Version::Hash(&first)).unwrap();
        assert!(content.ends_with("$Id$ $Format:%H$\n"), "{content}");
        assert!(!mark.exists());

        // What is missing is not downloaded.
        let (start, end) = blob.split_at(2);
        fs::remove_file(folder.join(".git/objects").join(start).join(end)).unwrap();
        let error = fixture.error(Version::Hash(&first));
        assert!(error.contains("does not download"), "{error}");
        let error = fixture.error(Version::Hash(&"1".repeat(40)));
        assert!(error.contains("does not download"), "{error}");
        assert!(!mark.exists());
    }

    #[test]
    fn objects_of_other_repositories_are_not_read() {
        let fixture = Fixture::new();
        fixture.repository("private");
        let secret = fixture.git("private", &["rev-parse", "HEAD"]);
        let private = fixture.root.join("private/.git");
        let git_dir = fixture.root.join("main/.git");
        let objects = git_dir.join("objects");
        let hidden = Version::Reference("hidden");
        fs::write(git_dir.join("refs/heads/hidden"), format!("{secret}\n")).unwrap();
        assert!(fixture.error(hidden).contains("does not download"));
        // Each case has to lead Git itself to the objects. Otherwise, it would show nothing.
        let refused = |reason: &str| {
            let name = format!("{secret}:file");
            assert_eq!(
                fixture.git("main", &["cat-file", "-p", &name]),
                "private first"
            );
            for version in [hidden, Version::Hash(&secret)] {
                let error = fixture.error(version);
                assert!(error.contains(reason), "{reason}: {error}");
            }
        };

        let alternates = objects.join("info/alternates");
        fs::write(&alternates, private.join("objects").to_str().unwrap()).unwrap();
        refused("borrows objects");
        fs::remove_file(alternates).unwrap();

        let own = fixture.root.join("own");
        let replace = |links: &[&str], reason: &str| {
            fs::rename(&objects, &own).unwrap();
            fs::create_dir_all(objects.join("pack")).unwrap();
            for link in links {
                let place = objects.join(link);
                let _ = fs::remove_dir(&place);
                symlink(private.join("objects").join(link), place).unwrap();
            }
            refused(reason);
            fs::remove_dir_all(&objects).unwrap();
            fs::rename(&own, &objects).unwrap();
        };
        let names = |folder: &str| -> Vec<String> {
            let entries = fs::read_dir(private.join("objects").join(folder)).unwrap();
            let name = |entry: std::io::Result<fs::DirEntry>| {
                entry.unwrap().file_name().into_string().unwrap()
            };
            entries.map(name).collect()
        };
        let loose = names("");
        let loose: Vec<_> = loose.iter().filter(|name| name.len() == 2).collect();
        assert_eq!(loose.len(), 3);
        replace(
            &loose.iter().map(|name| name.as_str()).collect::<Vec<_>>(),
            "is no usual file",
        );
        fixture.git("private", &["repack", "-a", "-d", "-q"]);
        replace(&["pack"], "is no usual file");
        let packs: Vec<_> = names("pack")
            .iter()
            .map(|name| format!("pack/{name}"))
            .collect();
        replace(
            &packs.iter().map(String::as_str).collect::<Vec<_>>(),
            "is no usual file",
        );
        fs::rename(&objects, &own).unwrap();
        symlink(private.join("objects"), &objects).unwrap();
        refused("is no folder");
        fs::remove_file(&objects).unwrap();
        fs::rename(&own, &objects).unwrap();

        // An index of several packs names their files. Here, the name has the same length, so nothing else in the index
        // changes.
        let packs = private.join("objects/pack");
        let long = format!("pack-{}", "a".repeat(100));
        for name in names("pack") {
            let (_, ending) = name.rsplit_once('.').unwrap();
            fs::rename(packs.join(&name), packs.join(format!("{long}.{ending}"))).unwrap();
        }
        fixture.git("private", &["multi-pack-index", "write"]);
        let mut index = fs::read(packs.join("multi-pack-index")).unwrap();
        fs::remove_file(packs.join("multi-pack-index")).unwrap();
        for name in names("pack") {
            let (_, ending) = name.rsplit_once('.').unwrap();
            fs::rename(packs.join(&name), packs.join(format!("pack-b.{ending}"))).unwrap();
        }
        let long = format!("{long}.idx");
        let place = index
            .windows(long.len())
            .position(|part| part == long.as_bytes())
            .unwrap();
        let mut name = b"../../../../private/.git/objects/pack/pack-b.idx".to_vec();
        name.resize(long.len(), 0);
        index.splice(place..place + long.len(), name);
        fs::write(objects.join("pack/multi-pack-index"), index).unwrap();
        refused("does not download");
        fs::remove_file(objects.join("pack/multi-pack-index")).unwrap();

        // Another shared folder, or another Git folder
        fs::write(git_dir.join("commondir"), private.to_str().unwrap()).unwrap();
        assert!(fixture.error(hidden).contains("does not refer back"));
        fs::rename(&git_dir, fixture.root.join("moved")).unwrap();
        fs::write(&git_dir, format!("gitdir: {}\n", private.display())).unwrap();
        assert!(fixture.error(hidden).contains("does not refer back"));
        fs::remove_file(&git_dir).unwrap();
        symlink(&private, &git_dir).unwrap();
        assert!(fixture.error(hidden).contains("does not refer back"));
    }

    /// All files are small, so a limit without an effect is harmless here.
    #[test]
    fn git_cannot_use_endless_memory() {
        let fixture = Fixture::new();
        let git_dir = fixture.root.join("main/.git");
        let large = fixture.root.join("large");
        fs::write(&large, "a".repeat(4 << 20)).unwrap();
        let tree = fixture.git("main", &["rev-parse", "HEAD^{tree}"]);
        let path = large.to_str().unwrap();
        let commit = fixture.git("main", &["commit-tree", "-F", path, &tree]);
        symlink(&large, git_dir.join("refs/heads/link")).unwrap();
        let repository = Repository::open(&fixture.root.join("main"))
            .unwrap()
            .unwrap();
        let git = Git::new("git".into());
        let check = |version| {
            let find = |max| Commit::find_with(&git, &repository, version, max);
            let error = find(1 << 20).unwrap_err().to_string();
            assert!(error.contains("over limit"), "{version:?}: {error}");
        };
        check(Version::Reference("link"));
        check(Version::Hash(&commit));
        fixture.git("main", &["config", "include.path", path]);
        check(Version::Reference("main"));
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        let fixture = Fixture::new();
        let folder = fixture.root.join("main");
        fs::create_dir(folder.join("sub")).unwrap();
        fs::write(folder.join("sub/file"), "x").unwrap();
        fixture.commit("main", "second");
        let tree = fixture.git("main", &["rev-parse", "HEAD:sub"]);
        let (start, end) = tree.split_at(2);
        fs::remove_file(folder.join(".git/objects").join(start).join(end)).unwrap();
        let commit = fixture.find("main", Version::Reference("main")).unwrap();
        let error = commit.entries().unwrap_err().to_string();
        assert!(error.contains("cannot list the files"), "{error}");
    }
}
