//! Decides which folders of the host a session sees.

use std::{
    ffi::OsString,
    fmt, fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Error, Result, anyhow, bail, ensure};
use hotdesk_files::open_plain;
use hotdesk_notice::printable;
use hotdesk_repository::{Alias, Git, Lost, Repository, project};
use hotdesk_rules::{Access, HOME, Link, Mount, Rule};

/// Folders that belong to the system in the VM, or to that of the host. On macOS, `/System` also
/// contains a second path to every file.
const SYSTEM: &[&str] = &[
    "/Applications",
    "/Library",
    "/System",
    "/bin",
    "/boot",
    "/dev",
    "/etc",
    "/lib",
    "/nix",
    "/private/etc",
    "/private/var",
    "/proc",
    "/root",
    "/run",
    "/sbin",
    "/sys",
    "/tmp",
    "/usr",
    "/var",
];

/// Exceptions, where macOS keeps temporary files.
const TEMPORARY: &[&str] = &["/private/var/folders", "/private/var/tmp"];

/// Where Nix keeps what it has built. Every user of the host can read it, and nothing in it changes.
const STORE: &str = "/nix/store";

/// Stands for the project if there is none. By convention, nobody creates it.
pub const NOWHERE: &str = "/nonexistent";

/// What the user wants.
#[derive(Debug)]
pub struct Request<'a> {
    /// The folder in which the user has started hotdesk.
    pub current: &'a Path,
    pub added: &'a [Added],
    /// Whether the VM can read the other worktrees of the project.
    pub other_worktrees: bool,
    pub home: &'a Path,
    /// hotdesk's own folders. A VM that could write to them could change the next one.
    pub own: &'a [&'a Path],
    /// Where agents keep their state, whether this session gets it or not. They may not exist.
    pub states: &'a [PathBuf],
    /// The folder in hotdesk's own ones with the states that only VMs use. VMs can write to what is in it.
    pub own_states: &'a Path,
}

/// A folder besides the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Added {
    pub path: PathBuf,
    pub read_only: bool,
    /// Where the user has asked for it, for messages. Not needed for an option, which the user has just
    /// written.
    pub origin: Option<String>,
}

impl Added {
    /// The message has one line, whatever the folder is called.
    fn explain<T>(&self, result: Result<T>) -> Result<T> {
        let result = match &self.origin {
            Some(origin) => result.with_context(|| format!("cannot use {origin}")),
            None => result,
        };
        result.map_err(|error| {
            Error::msg(AddedError {
                path: self.path.clone(),
                message: printable(&format!("{error:#}")),
            })
        })
    }
}

/// Says which added folder is wrong, for those who want to find all mistakes.
#[derive(Debug)]
pub struct AddedError {
    path: PathBuf,
    message: String,
}

impl AddedError {
    /// Whether this is about the folder, which can also be named by another path.
    pub fn is_about(&self, added: &Added) -> bool {
        real(&added.path) == real(&self.path)
    }
}

impl fmt::Display for AddedError {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

#[derive(Debug)]
pub struct Folders {
    /// The folder in which the user has started hotdesk, without links.
    pub current: PathBuf,
    /// Also without links
    pub project: PathBuf,
    /// All others that the user has asked for, without links
    pub added: Vec<PathBuf>,
    /// Those that the agent can write to, the project first.
    pub repositories: Vec<Repository>,
    /// Everything else that belongs to the repository of the project: its worktrees and the shared Git
    /// folder. Another session could write to them.
    related: Vec<PathBuf>,
    pub rules: Vec<Rule>,
    /// What does not work as the user may expect.
    pub warnings: Vec<String>,
    limits: Limits,
    /// hotdesk's own folders, as the user has named them
    own: Vec<PathBuf>,
    /// Every folder with an agent's state that a VM can have, without links
    states: Vec<PathBuf>,
    /// The one of hotdesk with the states that only VMs use, without links
    own_states: PathBuf,
}

fn is_together(mount: &Mount) -> bool {
    mount.access == Access::Optional { together: true }
}

fn writable(rules: &[Rule]) -> Vec<&Path> {
    let sources = rules.iter().filter_map(|rule| match rule {
        Rule::Mount(Mount {
            source,
            access: Access::Writable,
            ..
        }) => Some(source.as_path()),
        _ => None,
    });
    sources.collect()
}

/// Resolves the links. Fails if one of them is in a folder that a VM can write to, or if this cannot be found
/// out. A host that ignores upper and lower case can call the result something else, see [`usual_name`].
fn follow_in(path: &Path, writable: &[&Path]) -> Result<PathBuf> {
    let (links, end) = links(path)?;
    for place in links.iter().chain([&real(&end)]) {
        ensure!(
            !is_second_path(place),
            "{} cannot be compared with the folders that an agent can change. Use the usual path instead",
            path.display()
        );
    }
    let is_writable = |link: &Path| writable.iter().any(|folder| link.starts_with(folder));
    if let Some(link) = links.into_iter().find(|link| is_writable(link)) {
        bail!(
            "{} leads through the link {}, which an agent can change, because the VM can write to \
             that folder. Use the real path instead",
            path.display(),
            link.display()
        );
    }
    Ok(end)
}

/// The path that the host itself uses for a path without links. On a host that ignores upper and lower case, only this
/// one can be compared with others. Neither has to exist. A VM can put a link there at any moment, and resolving that
/// one would let it choose the folder. So this fails unless both are the same without that.
fn usual_name(path: PathBuf) -> Result<PathBuf> {
    for parent in path.ancestors() {
        // Whatever the reason is, it stays a path without links.
        let Ok(usual) = fs::canonicalize(parent) else {
            continue;
        };
        if usual == parent {
            break;
        }
        let is_same = match (number(parent), number(&usual)) {
            (Ok(number), Ok(other)) => number == other,
            _ => false,
        };
        ensure!(is_same, "{} is changing at the moment", path.display());
        let rest = path.strip_prefix(parent)?;
        return Ok(usual.components().chain(rest.components()).collect());
    }
    Ok(path)
}

/// Stands for a file or folder on this host. Fails if any part of the path is a link.
fn number(path: &Path) -> Result<(u64, u64)> {
    let metadata = open_plain(path)?.metadata()?;
    Ok((metadata.dev(), metadata.ino()))
}

/// Whether this is a place where macOS shows every file a second time. Links to it stay as they are when they
/// are resolved, so the same file has two real paths.
fn is_second_path(path: &Path) -> bool {
    let is_hidden = |name: &std::ffi::OsStr| name.as_bytes().starts_with(b".");
    // `~` can stand for the home folder.
    path.is_absolute()
        && (path.starts_with("/System/Volumes") || path.iter().nth(1).is_some_and(is_hidden))
}

/// Finds everything that has to be mounted so that the project and the added folders work.
pub fn find(request: &Request, git: &Git) -> Result<Folders> {
    find_outside(SYSTEM, request, git)
}

/// The same as if the project was an empty folder at [`NOWHERE`], wherever the user is. This is only good for checking
/// everything else, and never for a session.
pub fn find_without_project(request: &Request, git: &Git) -> Result<Folders> {
    let limits = Limits::new(SYSTEM, request.home, request.own);
    find_for(
        Path::new(NOWHERE),
        Path::new(NOWHERE),
        &limits,
        request,
        git,
    )
}

/// Fails if no session can ever start in this folder, because it contains the home folder or belongs to the system.
pub fn check_current(current: &Path, home: &Path) -> Result<()> {
    let limits = Limits::new(SYSTEM, home, &[]);
    // If it cannot be used at all, that is another problem.
    fs::canonicalize(current).map_or(Ok(()), |current| {
        limits.check(project(&current, &limits.home))
    })
}

/// Fails if this folder only belongs to its project because something has lost its `.git`. [`find`] fails for the same
/// reason. This is for a caller that has to know it before that.
pub fn check_git(current: &Path, home: &Path, git: &Git) -> Result<()> {
    let current = fs::canonicalize(current).context("cannot use the current folder")?;
    match Repository::open(project(&current, &real(home)))? {
        Some(repository) => check_lost(&repository, &current, git),
        None => Ok(()),
    }
}

/// Fails if no VM on any computer may see this folder. Looks at nothing, so this is only certain for some folders.
/// `home` stands for the home folder.
pub fn check_anywhere(folder: &Path, home: &Path) -> Result<()> {
    // Could be a link to a folder that is possible. On macOS, /tmp itself is one.
    let may_be_link = |system: &&str| folder != Path::new(system) && folder.starts_with(system);
    if folder == Path::new("/tmp") || SYSTEM.iter().any(may_be_link) {
        return Ok(());
    }
    let limits = Limits {
        system: SYSTEM,
        home: home.to_owned(),
        own: Vec::new(),
    };
    limits.check(folder)
}

fn find_outside(system: &'static [&str], request: &Request, git: &Git) -> Result<Folders> {
    let limits = Limits::new(system, request.home, request.own);
    let current = fs::canonicalize(request.current).context("cannot use the current folder")?;
    let project = project(&current, &limits.home);
    limits.check(project)?;
    find_for(&current, project, &limits, request, git)
}

/// Both folders are free of links, and a VM may see them.
fn find_for(
    current: &Path,
    project: &Path,
    limits: &Limits,
    request: &Request,
    git: &Git,
) -> Result<Folders> {
    let mut warnings = Vec::new();
    let added = resolve(request.added, limits, &mut warnings)?;
    let mut found = Folders {
        current: current.to_owned(),
        project: project.to_owned(),
        added: added.iter().map(|added| added.path.clone()).collect(),
        repositories: Vec::new(),
        related: Vec::new(),
        rules: Vec::new(),
        warnings,
        limits: limits.clone(),
        own: request.own.iter().map(|&own| own.to_owned()).collect(),
        // One that no VM may see is a mistake, but only the profile that names it does not start.
        states: (request.states.iter().map(|state| real(state)))
            .filter(|state| limits.check(state).is_ok())
            .chain([real(request.own_states)])
            .collect(),
        own_states: real(request.own_states),
    };
    // Folders that have to be writable, and what needs them.
    let mut writable = vec![(project.to_owned(), project.to_owned())];
    found.mount(project, Access::Writable);
    if let Some(repository) = Repository::open(project)? {
        check_lost(&repository, current, git)?;
        if needs_git_dir(&repository, &added, limits, git)? {
            found.mount(&repository.common_dir, Access::Writable);
            writable.push((repository.common_dir.clone(), project.to_owned()));
        }
        // Without them, Git would take them for deleted.
        let worktrees = repository.other_worktrees(git)?;
        found.link(repository.aliases());
        found.link(worktrees.aliases);
        // An agent can make Git forget the main one.
        found.related = [
            repository.common_dir.clone(),
            repository.main_worktree().to_owned(),
        ]
        .into_iter()
        .chain(worktrees.folders.iter().cloned())
        .collect();
        for folder in worktrees.folders {
            found.other_worktree(&folder, &repository, request.other_worktrees);
        }
        found.repositories.push(repository);
    }

    for folder in added.iter().filter(|added| !added.read_only) {
        let path = &folder.path;
        found.mount(path, Access::Writable);
        writable.push((path.clone(), path.clone()));
        if let Some(repository) = folder.explain(Repository::open(path))? {
            if folder.explain(needs_git_dir(&repository, &added, limits, git))? {
                found.mount(&repository.common_dir, Access::Writable);
                writable.push((repository.common_dir.clone(), path.clone()));
            }
            found.link(repository.aliases());
            found.repositories.push(repository);
        }
    }

    for added_folder in added.iter().filter(|added| added.read_only) {
        let path = &added_folder.path;
        if let Some((folder, user)) = writable.iter().find(|(outer, _)| path.starts_with(outer)) {
            let reason = if folder == user {
                let is_reason = |added: &&Added| !added.read_only && added.path == *user;
                let origin = added.iter().find(is_reason);
                let origin = origin.and_then(|added| added.origin.as_ref());
                let origin = origin.map_or_else(String::new, |origin| format!(" for {origin}"));
                format!("{} has to be writable{origin}", folder.display())
            } else {
                format!("{} needs to write to {}", user.display(), folder.display())
            };
            let error = anyhow!("{} cannot be read-only, because {reason}", path.display());
            return added_folder.explain(Err(error));
        }
        found.mount(path, Access::ReadOnly);
        // Reading files is still possible without Git.
        let repository = Repository::open(path).and_then(|repository| match repository {
            Some(repository) => {
                Ok(needs_git_dir(&repository, &added, limits, git)?.then_some(repository))
            }
            None => Ok(None),
        });
        match repository {
            Ok(Some(repository)) => {
                found.mount(&repository.common_dir, Access::Readable);
                found.link(repository.aliases());
            }
            Ok(None) => {}
            Err(error) => found.warnings.push(format!(
                "Git will not work in {}: {error:#}",
                path.display()
            )),
        }
    }
    found.check_own(None)?;
    Ok(found)
}

/// Finds the real folders, checks and merges them.
fn resolve(folders: &[Added], limits: &Limits, warnings: &mut Vec<String>) -> Result<Vec<Added>> {
    let mut added = Vec::<Added>::new();
    for wanted in folders {
        let path = &wanted.path;
        let find = || {
            let folder =
                fs::canonicalize(path).with_context(|| format!("cannot add {}", path.display()))?;
            ensure!(folder.is_dir(), "{} is not a folder", folder.display());
            limits.check(&folder)?;
            Ok(folder)
        };
        let folder = wanted.explain(find())?;
        if std::path::absolute(path).is_ok_and(|path| path != folder) {
            // An agent could have replaced it with a link.
            warnings.push(format!(
                "{} is {} in reality",
                path.display(),
                folder.display()
            ));
        }
        match added.iter_mut().find(|other| other.path == folder) {
            // Writable wins.
            Some(other) if other.read_only && !wanted.read_only => {
                other.read_only = false;
                other.origin.clone_from(&wanted.origin);
            }
            Some(_) => {}
            None => added.push(Added {
                path: folder,
                ..wanted.clone()
            }),
        }
    }
    Ok(added)
}

impl Folders {
    /// Whether the VM should see other worktrees.
    pub fn has_other_worktrees(&self) -> bool {
        let mut rules = self.rules.iter();
        rules.any(|rule| matches!(rule, Rule::Mount(mount) if is_together(mount)))
    }

    /// For a system that cannot share all other worktrees together. The VM gets only a few then.
    pub fn share_worktrees_apart(&mut self) {
        for rule in &mut self.rules {
            if let Rule::Mount(mount) = rule
                && is_together(mount)
            {
                mount.access = Access::Optional { together: false };
            }
        }
    }

    /// Fails if a VM could change this file, which decides what the next one gets, or create it if it does not
    /// exist. That includes the VMs of other sessions in the same repository. `state` is another folder that
    /// the VM can write to, if there is one.
    pub fn check_out_of_reach(&self, file: &Path, state: Option<&Path>) -> Result<()> {
        let folders = self.within_reach(state);
        let real = usual_name(follow_in(file, &folders)?)?;
        for folder in folders {
            ensure!(
                !real.starts_with(folder),
                "an agent could change it, because it is in {}. Move it out of there",
                folder.display()
            );
        }
        Ok(())
    }

    /// Resolves the links on the way to a file or folder. Fails if a VM could change one of them, because it could
    /// then name any other.
    pub fn follow(&self, path: &Path, state: Option<&Path>) -> Result<PathBuf> {
        follow_in(path, &self.within_reach(state))
    }

    /// The same, with the name that the host itself uses, so that the result can be compared with other paths.
    pub fn follow_to_name(&self, path: &Path, state: Option<&Path>) -> Result<PathBuf> {
        usual_name(self.follow(path, state)?)
    }

    /// The same as [`Folders::follow`] for a file that the VM gets a copy of. The file itself may be within reach: an
    /// agent only decides about its content then. An agent may also change a link if the file is in the Nix store: with
    /// links in its state, it gets everything from there anyway. What this returns must not be resolved again, because
    /// only this path was checked.
    pub fn follow_to_copy(&self, file: &Path, state: Option<&Path>) -> Result<PathBuf> {
        let file = self.follow_to_copy_from(Path::new(STORE), file, state)?;
        self.limits.check_own(&usual_name(file.clone())?)?;
        Ok(file)
    }

    fn follow_to_copy_from(
        &self,
        store: &Path,
        file: &Path,
        state: Option<&Path>,
    ) -> Result<PathBuf> {
        self.follow(file, state).or_else(|error| match links(file) {
            // It has no links, also if the way has changed since the first look.
            Ok((_, end)) if end.starts_with(store) => Ok(end),
            _ => Err(error),
        })
    }

    /// Returns the folder of a dev shell without links, or fails if a VM must not see it, or if an agent could have
    /// chosen it. `state` is the same as for the other checks. This must not be resolved again: another session can
    /// put a link there at any moment.
    pub fn usable(&self, folder: &Path, state: Option<&Path>) -> Result<PathBuf> {
        let folder = self.follow_to_name(folder, state)?;
        self.limits.check(&folder)?;
        Ok(folder)
    }

    /// The same for the folder with an agent's state, which every VM with this state can write to. It does not have to
    /// exist. What this returns is the `state` for the other checks.
    pub fn state(&self, folder: &Path) -> Result<PathBuf> {
        let real = self.usable(folder, None)?;
        // A link in the folder itself can also lead to it.
        self.follow(folder, Some(&real))?;
        self.check_own(Some(&real))?;
        Ok(real)
    }

    /// The same for a state that hotdesk keeps for VMs. This is the only way to something in hotdesk's own folders, so it
    /// has to be the content of a single state, and not a link.
    pub fn own_state(&self, folder: &Path) -> Result<PathBuf> {
        self.check_own(None)?;
        let folder = real(folder);
        ensure!(
            folder.file_name().is_some_and(|name| name == "content")
                && folder.parent().and_then(Path::parent) == Some(&self.own_states),
            "{} is not a state that hotdesk keeps for VMs",
            folder.display()
        );
        Ok(folder)
    }

    /// Fails if an agent could move hotdesk's own data.
    fn check_own(&self, state: Option<&Path>) -> Result<()> {
        for own in &self.own {
            self.follow(own, state)
                .context("cannot use the folder for hotdesk's own data")?;
        }
        Ok(())
    }

    /// Fails if an agent could have chosen a folder that a file with settings names, through a link that it can
    /// change. Somebody who writes an option looks at the folder now, but such a file stays the same.
    pub fn check_added(&self, added: &[Added], state: Option<&Path>) -> Result<()> {
        for folder in added.iter().filter(|added| added.origin.is_some()) {
            let check = || {
                // An agent has no influence on this path. Another session can put a link there at any moment, so
                // it must not be resolved again: what is mounted has to be the same folder without that.
                let wanted = self.follow(&folder.path, state)?;
                let wanted = number(&wanted)
                    .with_context(|| format!("cannot open {}", folder.path.display()))?;
                let is_wanted = |rule: &Rule| match rule {
                    Rule::Mount(mount) => number(&mount.source).is_ok_and(|found| found == wanted),
                    _ => false,
                };
                ensure!(
                    self.rules.iter().any(is_wanted),
                    "{} is changing at the moment",
                    folder.path.display()
                );
                Ok(())
            };
            folder.explain(check())?;
        }
        Ok(())
    }

    /// Everything that a VM of this repository could write to, and the state of all agents, which VMs of any project
    /// can have
    fn within_reach<'a>(&'a self, state: Option<&'a Path>) -> Vec<&'a Path> {
        let mut folders = writable(&self.rules);
        folders.extend(
            self.related
                .iter()
                .chain(&self.states)
                .map(PathBuf::as_path),
        );
        folders.extend(state);
        folders
    }

    /// Stands for the project in everything that hotdesk keeps for it. All worktrees of a repository are
    /// one project here.
    pub fn identity(&self) -> &Path {
        self.repository()
            .map_or(&self.project, Repository::main_worktree)
    }

    /// That of the project, if it uses Git
    pub fn repository(&self) -> Option<&Repository> {
        let mut repositories = self.repositories.iter();
        repositories.find(|repository| repository.folder == self.project)
    }

    fn mount(&mut self, folder: &Path, access: Access) {
        self.rules
            .push(Rule::Mount(Mount::same_path(folder, access)));
    }

    fn other_worktree(&mut self, folder: &Path, repository: &Repository, is_visible: bool) {
        // Git never forgets the main one, which contains the shared Git folder.
        let is_main = repository.common_dir.starts_with(folder);
        if let Err(error) = self.limits.check(folder) {
            if !is_main {
                self.warnings.push(format!(
                    "do not run `git worktree prune` in the VM. Git would forget the worktree {}, which the VM cannot \
                     see: {error:#}",
                    folder.display()
                ));
            }
            return;
        }
        if is_visible {
            self.mount(folder, Access::Optional { together: true });
        }
        // Enough for Git to know that it still exists
        if !is_main {
            self.rules.push(Rule::Placeholder(folder.join(".git")));
        }
    }

    fn link(&mut self, aliases: Vec<Alias>) {
        self.rules.extend(aliases.into_iter().map(|alias| {
            Rule::Link(Link {
                path: alias.path,
                destination: alias.real,
            })
        }));
    }
}

/// Fails if the project is only that large because something in it has lost its `.git`.
fn check_lost(repository: &Repository, current: &Path, git: &Git) -> Result<()> {
    let (what, folder, how) = match repository.lost(current, git)? {
        None => return Ok(()),
        Some(Lost::Worktree(folder)) => ("worktree", folder, " with 'git worktree repair'"),
        // Git's own command for it overwrites what is not committed.
        Some(Lost::Submodule(folder)) => ("submodule", folder, ""),
    };
    bail!(
        "{} is a {what} without its .git, so the VM could write to all of {project}. Restore the .git{how}, or start \
         hotdesk in {project} if that is what you want",
        folder.display(),
        project = repository.folder.display()
    );
}

/// Whether the shared Git folder has to be mounted in addition to the worktree. Fails if it is
/// not certain that the two belong together.
fn needs_git_dir(
    repository: &Repository,
    added: &[Added],
    limits: &Limits,
    git: &Git,
) -> Result<bool> {
    let git_dir = &repository.common_dir;
    if repository.is_self_contained() {
        return Ok(false);
    }
    if !repository.is_confirmed(git)? {
        ensure!(
            added.iter().any(|added| git_dir.starts_with(&added.path)),
            "{folder} uses the Git data in {git_dir}, which does not refer back to it. An agent \
             could have changed that, so hotdesk does not mount it by itself. If this is right, \
             allow it with --add-dir {git_dir}. If a worktree was moved, 'git worktree repair' \
             helps",
            folder = repository.folder.display(),
            git_dir = git_dir.display()
        );
        return Ok(false);
    }
    limits.check(git_dir)?;
    Ok(true)
}

/// What no VM may see.
#[derive(Debug, Clone)]
struct Limits {
    system: &'static [&'static str],
    home: PathBuf,
    own: Vec<PathBuf>,
}

impl Limits {
    fn new(system: &'static [&'static str], home: &Path, own: &[&Path]) -> Self {
        Self {
            system,
            home: real(home),
            own: own.iter().map(|folder| real(folder)).collect(),
        }
    }

    /// Fails for hotdesk's own folders, and everything in them or around them.
    fn check_own(&self, path: &Path) -> Result<()> {
        for own in &self.own {
            ensure!(
                !own.starts_with(path) && !path.starts_with(own),
                "{} cannot be used in a VM, because hotdesk keeps its own data in {}",
                path.display(),
                own.display()
            );
        }
        Ok(())
    }

    fn check(&self, folder: &Path) -> Result<()> {
        let name = folder.display();
        ensure!(
            !self.home.starts_with(folder),
            "{name} contains the whole home folder, with passwords and keys. Choose a folder in it"
        );
        self.check_own(folder)?;
        ensure!(
            !is_second_path(folder),
            "{name} cannot be used in a VM. Use the usual path of this folder"
        );
        // A folder in it does not get in the way, and the user of a Linux host can have the same home folder.
        // That is so if the host itself is one of hotdesk's VMs.
        ensure!(
            !Path::new(HOME).starts_with(folder),
            "{name} cannot be used in a VM, because {HOME} belongs to the system"
        );
        let is_temporary = TEMPORARY
            .iter()
            .any(|parent| folder.starts_with(parent) && folder != Path::new(parent));
        for system in self.system.iter().map(Path::new) {
            ensure!(
                is_temporary || (!system.starts_with(folder) && !folder.starts_with(system)),
                "{name} cannot be used in a VM, because {} belongs to the system",
                system.display()
            );
        }
        Ok(())
    }
}

/// Resolves links in the part of the path that exists.
pub fn real(path: &Path) -> PathBuf {
    let mut missing = Vec::<OsString>::new();
    for parent in path.ancestors() {
        if let Ok(mut real) = fs::canonicalize(parent) {
            real.extend(missing.iter().rev());
            return real;
        }
        missing.extend(parent.file_name().map(ToOwned::to_owned));
    }
    path.to_owned()
}

/// Every link on the way to an absolute path, also those that other links lead to, and where the path leads
/// in the end. Each link is where it really is. Fails for a circle, because that leads nowhere.
fn links(path: &Path) -> Result<(Vec<PathBuf>, PathBuf)> {
    // As in the system. More only happen in a circle.
    const MAX: usize = 40;
    let mut links = Vec::new();
    let mut real = PathBuf::new();
    let mut rest = path.to_owned();
    loop {
        let mut parts = rest.components();
        let Some(part) = parts.next() else {
            return Ok((links, real));
        };
        ensure!(
            links.len() <= MAX,
            "{} leads through too many links",
            path.display()
        );
        let after = parts.as_path().to_owned();
        if part == Component::ParentDir {
            real.pop();
        } else {
            // An absolute path replaces the one before.
            real.push(part);
        }
        let link = real.clone();
        rest = match fs::read_link(&link) {
            Ok(destination) => {
                real.pop();
                // A host that ignores upper and lower case could make it look like another folder.
                let folder = fs::canonicalize(&real).unwrap_or_else(|_| real.clone());
                links.push(folder.join(link.file_name().unwrap_or_default()));
                destination.join(after)
            }
            Err(_) => after,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_rules::Plan;
    use std::os::unix::fs::symlink;
    use tempfile::TempDir;

    struct Host {
        _folder: TempDir,
        root: PathBuf,
    }

    impl Host {
        /// Has a home folder, a repository with a linked worktree, and some other folders.
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            let root = fs::canonicalize(folder.path()).unwrap();
            for path in [
                "home/main/.git/objects",
                "home/main/.git/refs",
                "home/main/.git/worktrees/tree",
                "home/main/sub",
                "home/tree",
                "home/data/sub",
            ] {
                fs::create_dir_all(root.join(path)).unwrap();
            }
            let host = Self {
                _folder: folder,
                root,
            };
            let git_dir = host.path("main/.git");
            fs::write(git_dir.join("HEAD"), "").unwrap();
            let entry = git_dir.join("worktrees/tree");
            fs::write(entry.join("commondir"), "../..").unwrap();
            let dot_git = host.path("tree/.git");
            fs::write(entry.join("gitdir"), dot_git.to_str().unwrap()).unwrap();
            fs::write(dot_git, format!("gitdir: {}", entry.display())).unwrap();
            host
        }

        fn path(&self, path: &str) -> PathBuf {
            self.root.join("home").join(path)
        }

        /// The folders that are mounted, relative to the home folder. Writable ones are marked.
        fn mounts(&self, current: &str, added: &[&str]) -> Result<Vec<String>> {
            let plan = Plan::new(self.find(current, added, true)?.rules)?;
            let text = |mount: &Mount| {
                let path = mount.source.strip_prefix(self.path("")).unwrap().display();
                let writable = mount.access == Access::Writable;
                format!("{path}{}", if writable { " w" } else { "" })
            };
            Ok(plan.mounts.iter().map(text).collect())
        }

        fn find(&self, current: &str, added: &[&str], other_worktrees: bool) -> Result<Folders> {
            let added: Vec<_> = added
                .iter()
                .map(|text| Added {
                    path: self.path(text.trim_end_matches(":ro")),
                    read_only: text.ends_with(":ro"),
                    origin: None,
                })
                .collect();
            let request = Request {
                current: &self.path(current),
                added: &added,
                other_worktrees,
                home: &self.path(""),
                own: &[
                    &self.path(".cache/hotdesk"),
                    &self.path(".local/state/hotdesk"),
                ],
                states: &[],
                own_states: Path::new(NOWHERE),
            };
            // Nix runs these tests in a folder that belongs to the system.
            find_outside(&[], &request, &Git::new("false".into()))
        }

        fn error(&self, current: &str, added: &[&str]) -> String {
            self.mounts(current, added).unwrap_err().to_string()
        }
    }

    #[test]
    fn a_folder_that_does_not_exist_can_be_checked() {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        fs::create_dir(root.join("home")).unwrap();
        symlink("home", root.join("link")).unwrap();
        let home = root.join("home");
        let limits = Limits {
            system: &[],
            home: home.clone(),
            own: vec![root.join("cache")],
        };
        let missing = real(&root.join("link/a/b"));
        assert_eq!(missing, home.join("a/b"));
        assert!(limits.check(&missing).is_ok());
        assert!(limits.check(&real(&root.join("link"))).is_err());
    }

    #[test]
    fn links_that_an_agent_can_change_are_refused() {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        for path in ["project", "read-only", "real/state"] {
            fs::create_dir_all(root.join(path)).unwrap();
        }
        for (link, destination) in [
            ("direct", "real/state"),
            ("read-only/link", "../real/state"),
            ("project/link", "../real/state"),
            ("project/parent", "../real"),
            ("chain", "project/link"),
            ("to-project", "project"),
            ("circle", "circle"),
        ] {
            symlink(destination, root.join(link)).unwrap();
        }
        symlink(root.join("project/link"), root.join("absolute")).unwrap();
        let rules = [
            Rule::Mount(Mount::same_path(&root.join("project"), Access::Writable)),
            Rule::Mount(Mount::same_path(&root.join("read-only"), Access::ReadOnly)),
        ];
        let check = |path: &str| follow_in(&root.join(path), &writable(&rules));
        for path in [
            "real/state",
            "direct",
            "read-only/link",
            "to-project",
            "to-project/state",
            "missing/state",
        ] {
            assert!(check(path).is_ok(), "{path}");
        }
        for path in ["circle", "circle/state"] {
            let error = check(path).unwrap_err().to_string();
            assert!(error.contains("too many links"), "{path}: {error}");
        }
        for path in [
            "project/link",
            "project/parent/state",
            "chain",
            "absolute",
            "to-project/link",
            "real/../project/link",
        ] {
            let error = check(path).unwrap_err().to_string();
            assert!(error.contains("project/"), "{path}: {error}");
        }
    }

    #[test]
    fn a_file_is_followed_unless_an_agent_can_change_the_way() {
        let host = Host::new();
        for folder in ["own", "state"] {
            fs::create_dir(host.path(folder)).unwrap();
        }
        for file in ["own/file", "main/file", "tree/file", "state/file"] {
            fs::write(host.path(file), "").unwrap();
        }
        symlink("file", host.path("own/link")).unwrap();
        symlink("../main/file", host.path("own/in")).unwrap();
        symlink("../main/out", host.path("own/through")).unwrap();
        symlink("loop", host.path("own/loop")).unwrap();
        for folder in ["main", "tree", "state"] {
            symlink("../own/file", host.path(folder).join("out")).unwrap();
            symlink("../own", host.path(folder).join("folder")).unwrap();
        }
        let folders = host.find("main", &[], true).unwrap();
        let follow = |path: &str| folders.follow(&host.path(path), Some(&host.path("state")));
        for (path, real) in [
            ("own/file", "own/file"),
            ("own/link", "own/file"),
            // What an agent writes there is no secret for it.
            ("main/file", "main/file"),
            ("tree/file", "tree/file"),
            ("state/file", "state/file"),
            ("own/in", "main/file"),
            ("missing", "missing"),
        ] {
            assert_eq!(follow(path).unwrap(), host.path(real), "{path}");
        }
        for path in [
            "main/out",
            "main/folder/file",
            "tree/out",
            "tree/folder/file",
            "state/out",
            "state/folder/file",
            "own/through",
        ] {
            let error = follow(path).unwrap_err().to_string();
            assert!(error.contains("an agent can change"), "{path}: {error}");
        }
        // Only on a host that ignores upper and lower case
        if host.path("MAIN/out").exists() {
            assert!(follow("MAIN/out").is_err());
        }
        // This leads nowhere.
        assert!(follow("own/loop").is_err());
    }

    #[test]
    fn an_agent_can_choose_a_copy_from_the_store() {
        let host = Host::new();
        for folder in ["store/package", "store-of-somebody", "own"] {
            fs::create_dir_all(host.path(folder)).unwrap();
        }
        for file in ["store/package/file", "store-of-somebody/file", "own/file"] {
            fs::write(host.path(file), "").unwrap();
        }
        for (link, destination) in [
            // As with Home Manager, where one package leads to another
            ("store/link", "store/package/file"),
            ("own/link", "store/package/file"),
            ("store/out", "own"),
            ("store/back", "main/in"),
            ("main/in", "store/link"),
            ("main/folder", "store/package"),
            ("main/out", "store/out/file"),
            ("main/back", "store/back"),
            ("main/similar", "store-of-somebody/file"),
            ("main/up", "store/package/../../own/file"),
        ] {
            symlink(host.path(destination), host.path(link)).unwrap();
        }
        let folders = host.find("main", &[], true).unwrap();
        let store = host.path("store");
        let follow = |path: &str| folders.follow_to_copy_from(&store, &host.path(path), None);
        for path in ["main/in", "main/folder/file", "main/back"] {
            assert_eq!(
                follow(path).unwrap(),
                host.path("store/package/file"),
                "{path}"
            );
            // For everything else, such as a folder, the link still counts.
            assert!(folders.follow(&host.path(path), None).is_err(), "{path}");
        }
        assert_eq!(follow("own/link").unwrap(), host.path("store/package/file"));
        for path in ["main/out", "main/similar", "main/up"] {
            let error = follow(path).unwrap_err().to_string();
            assert!(error.contains("an agent can change"), "{path}: {error}");
        }
        // The user can still do that.
        assert_eq!(follow("store/out/file").unwrap(), host.path("own/file"));
    }

    #[test]
    fn only_the_user_chooses_a_folder() {
        let host = Host::new();
        for folder in ["own", "state/inner", "tree/sub", "Case"] {
            fs::create_dir_all(host.path(folder)).unwrap();
        }
        for link in ["main/link", "tree/link", "state/link", "links"] {
            symlink(host.path("own"), host.path(link)).unwrap();
        }
        symlink(host.path("tree/sub"), host.path("to-tree")).unwrap();
        symlink(host.path("state"), host.path("to-state")).unwrap();
        symlink(".", host.path("state/itself")).unwrap();
        for other_worktrees in [true, false] {
            let folders = host.find("main", &[], other_worktrees).unwrap();
            let state = folders.state(&host.path("to-state")).unwrap();
            assert_eq!(state, host.path("state"));
            assert!(folders.state(&host.path("state/itself")).is_err());
            assert!(folders.state(&host.path("tree/link")).is_err());
            assert_eq!(
                folders.state(&host.path("links/new/state")).unwrap(),
                host.path("own/new/state")
            );
            let usable = |path: &str| folders.usable(&host.path(path), Some(&state));
            for (path, real) in [
                ("own", "own"),
                ("links", "own"),
                ("main/sub", "main/sub"),
                ("tree/sub", "tree/sub"),
                ("to-tree", "tree/sub"),
                ("state/inner", "state/inner"),
            ] {
                assert_eq!(usable(path).unwrap(), host.path(real), "{path}");
            }
            for path in ["main/link", "tree/link", "state/link"] {
                let error = usable(path).unwrap_err().to_string();
                assert!(error.contains("an agent can change"), "{path}: {error}");
            }
            assert!(usable(".cache/hotdesk/a").is_err());
            // Only on a host that ignores upper and lower case
            if host.path("case").exists() {
                assert_eq!(usable("case").unwrap(), host.path("Case"));
                assert_eq!(usable("case/New").unwrap(), host.path("Case/New"));
                fs::create_dir_all(host.path(".cache/hotdesk")).unwrap();
                assert!(usable(".CACHE/hotdesk").is_err());
            }
        }
    }

    #[test]
    fn an_agent_cannot_move_the_own_data() {
        let host = Host::new();
        fs::create_dir_all(host.path("state")).unwrap();
        fs::create_dir_all(host.path("own")).unwrap();
        for link in ["main/link", "tree/link", "state/link"] {
            symlink(host.path("own"), host.path(link)).unwrap();
        }
        let find_with = |own: &str, states: &[&str]| {
            let states: Vec<_> = states.iter().map(|state| host.path(state)).collect();
            let request = Request {
                current: &host.path("main"),
                added: &[],
                other_worktrees: true,
                home: &host.path(""),
                own: &[&host.path(own)],
                states: &states,
                own_states: Path::new(NOWHERE),
            };
            find_outside(&[], &request, &Git::new("false".into()))
        };
        let find = |own: &str| find_with(own, &[]);
        find("own").unwrap().state(&host.path("state")).unwrap();
        for own in ["main/link/hotdesk", "tree/link/hotdesk"] {
            let error = format!("{:#}", find(own).unwrap_err());
            assert!(error.contains("hotdesk's own data: "), "{error}");
        }
        assert!(find_with("state/link/hotdesk", &["state"]).is_err());
        let folders = find("state/link/hotdesk").unwrap();
        assert!(folders.state(&host.path("state")).is_err());
        folders.state(&host.path("other")).unwrap();
    }

    #[test]
    fn the_state_of_every_agent_is_in_reach() {
        let host = Host::new();
        for folder in ["claude/inner", "own", "link-to"] {
            fs::create_dir_all(host.path(folder)).unwrap();
        }
        fs::write(host.path("claude/file"), "").unwrap();
        symlink(host.path("own"), host.path("claude/b")).unwrap();
        // The user has moved the folder.
        symlink(host.path("claude"), host.path("moved")).unwrap();
        let find = |states: &[&str]| {
            let states: Vec<_> = states.iter().map(|state| host.path(state)).collect();
            let request = Request {
                current: &host.path("main"),
                added: &[],
                other_worktrees: true,
                home: &host.path(""),
                own: &[&host.path(".cache/hotdesk")],
                states: &states,
                own_states: &host.path(".cache/hotdesk/states"),
            };
            find_outside(&[], &request, &Git::new("false".into())).unwrap()
        };
        for state in ["claude", "moved"] {
            // The home folder and one that does not exist change nothing.
            let folders = find(&["", state, "missing/state", ".cache/hotdesk"]);
            assert_eq!(folders.states.len(), 3);
            let own = host.path(".cache/hotdesk/states/a/content");
            assert_eq!(folders.own_state(&own).unwrap(), own);
            for wrong in [
                "",
                "states",
                "states/a",
                "states/a/content/b",
                "projects/content",
                "accepted/a/content",
            ] {
                let wrong = host.path(".cache/hotdesk").join(wrong);
                assert!(folders.own_state(&wrong).is_err(), "{}", wrong.display());
            }
            // Every other way leads nowhere.
            for own in [
                "",
                "states",
                "states/a/content",
                "projects/a",
                "trusted",
                "accepted/a",
            ] {
                let own = host.path(".cache/hotdesk").join(own);
                for result in [
                    folders.state(&own),
                    folders.usable(&own, None),
                    folders.follow_to_copy(&own, None),
                ] {
                    let error = result.unwrap_err().to_string();
                    assert!(error.contains("its own data"), "{error}");
                }
            }
            assert!(folders.check_out_of_reach(&own.join("file"), None).is_err());
            for session in [None, Some(host.path("other"))] {
                let session = session.as_deref();
                assert!(folders.follow(&host.path("claude/b/key"), session).is_err());
                assert!(folders.usable(&host.path("claude/b"), session).is_err());
                let file = host.path("claude/file");
                assert_eq!(folders.follow(&file, session).unwrap(), file);
                assert!(folders.check_out_of_reach(&file, session).is_err());
                folders
                    .check_out_of_reach(&host.path("own/file"), session)
                    .unwrap();
            }
            // One state can be in another, but no agent may choose where.
            assert!(folders.state(&host.path("claude/b")).is_err());
            for path in ["claude/inner", "claude/new", state] {
                folders.state(&host.path(path)).unwrap();
            }
        }
        find(&[]).state(&host.path("claude/b")).unwrap();
    }

    #[test]
    fn worktrees_get_what_they_need() {
        let host = Host::new();
        for (current, added, expected) in [
            ("data/sub", &[] as &[&str], &["data/sub w"] as &[&str]),
            ("main/sub", &[], &["main w", "tree"]),
            ("tree", &[], &["main", "main/.git w", "tree w"]),
            // Only what Git needs
            ("data", &["tree"], &["data w", "main/.git w", "tree w"]),
            ("data", &["tree:ro"], &["data w", "main/.git", "tree"]),
            ("tree", &["main"], &["main w", "tree w"]),
            ("tree", &["main:ro"], &["main", "main/.git w", "tree w"]),
            ("main", &["tree:ro"], &["main w", "tree"]),
        ] {
            assert_eq!(
                host.mounts(current, added).unwrap(),
                expected,
                "{current} {added:?}"
            );
        }
    }

    #[test]
    fn a_worktree_that_no_vm_may_see_is_named() {
        let host = Host::new();
        let own = host.path(".cache/hotdesk/tree");
        fs::create_dir_all(own.parent().unwrap()).unwrap();
        fs::rename(host.path("tree"), &own).unwrap();
        let entry = host.path("main/.git/worktrees/tree/gitdir");
        fs::write(entry, own.join(".git").to_str().unwrap()).unwrap();
        for other_worktrees in [true, false] {
            let folders = host.find("main", &[], other_worktrees).unwrap();
            let [warning] = folders.warnings.as_slice() else {
                panic!("{:?}", folders.warnings);
            };
            assert!(warning.contains(own.to_str().unwrap()), "{warning}");
            let plan = Plan::new(folders.rules).unwrap();
            assert_eq!((plan.mounts.len(), plan.files.len()), (1, 0));
        }
    }

    #[test]
    fn other_worktrees_can_be_hidden() {
        let host = Host::new();
        for (current, mounts, files) in [
            ("main", &["main"] as &[&str], &["tree/.git"] as &[&str]),
            ("tree", &["main/.git", "tree"], &[]),
        ] {
            let folders = host.find(current, &[], false).unwrap();
            // Another session can still write to them.
            for file in ["main/file", "tree/file"] {
                let state = host.path("state");
                assert!(
                    folders
                        .check_out_of_reach(&host.path(file), Some(&state))
                        .is_err()
                );
            }
            let plan = Plan::new(folders.rules).unwrap();
            let sources: Vec<_> = plan.mounts.iter().map(|m| m.source.clone()).collect();
            assert_eq!(
                sources,
                mounts.iter().map(|m| host.path(m)).collect::<Vec<_>>()
            );
            let targets: Vec<_> = plan.files.iter().map(|f| f.target.clone()).collect();
            assert_eq!(
                targets,
                files.iter().map(|f| host.path(f)).collect::<Vec<_>>()
            );
            assert_eq!(plan.left_out, Vec::<PathBuf>::new());
        }
    }

    #[test]
    fn added_folders_are_merged() {
        let host = Host::new();
        for (added, expected) in [
            (
                &["data", "data:ro"],
                &["data w", "main w", "tree"] as &[&str],
            ),
            (&["data/sub", "data"], &["data w", "main w", "tree"]),
            (
                &["data/sub", "data:ro"],
                &["data", "data/sub w", "main w", "tree"],
            ),
            (&["main", "main/sub"], &["main w", "tree"]),
        ] {
            assert_eq!(host.mounts("main", added).unwrap(), expected, "{added:?}");
        }
    }

    #[test]
    fn nothing_that_should_be_read_only_becomes_writable() {
        let host = Host::new();
        for added in ["main:ro", "main/sub:ro"] {
            let message = host.error("main", &[added]);
            assert!(message.contains("cannot be read-only"), "{message}");
        }
        let git_dir = host.path("main/.git");
        for (current, added) in [
            ("tree", &["main/.git:ro"] as &[&str]),
            ("data", &["main/.git:ro", "tree"]),
            ("data", &["tree", "main/.git:ro"]),
        ] {
            let message = host.error(current, added);
            let reason = format!(
                "{} needs to write to {}",
                host.path("tree").display(),
                git_dir.display()
            );
            assert!(message.contains(&reason), "{message}");
        }
    }

    #[test]
    fn only_an_option_can_lead_through_a_link_of_an_agent() {
        let host = Host::new();
        fs::create_dir_all(host.path("own/data")).unwrap();
        symlink("../own/data", host.path("main/data")).unwrap();
        symlink("data", host.path("own/link")).unwrap();
        let check = |path: &str, origin: Option<&str>| {
            let added = [Added {
                path: host.path(path),
                read_only: true,
                origin: origin.map(ToOwned::to_owned),
            }];
            let request = Request {
                current: &host.path("main"),
                added: &added,
                other_worktrees: true,
                home: &host.path(""),
                own: &[],
                states: &[],
                own_states: Path::new(NOWHERE),
            };
            let folders = find_outside(&[], &request, &Git::new("false".into())).unwrap();
            folders.check_added(&added, Some(&host.path("state")))
        };
        check("main/data", None).unwrap();
        for path in ["own/data", "own/link"] {
            check(path, Some("the mount 'a'")).unwrap();
        }
        let error = check("main/data", Some("the mount 'a'")).unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains("cannot use the mount 'a': "), "{error}");
        assert!(error.contains("an agent can change"), "{error}");
    }

    #[test]
    fn a_link_that_changes_all_the_time_never_leads_elsewhere() {
        use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

        let host = Host::new();
        let secret = host.path("own/secret");
        fs::create_dir_all(&secret).unwrap();
        let data = host.path("main/data");
        fs::create_dir(&data).unwrap();
        symlink("../own/secret", host.path("main/link")).unwrap();
        let added = [Added {
            path: data.clone(),
            read_only: false,
            origin: Some("the mount 'a'".to_owned()),
        }];
        let git = Git::new("false".into());
        let has_ended = AtomicBool::new(false);
        let (mut reached, mut wrong) = (0, 0);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let (aside, link) = (host.path("main/aside"), host.path("main/link"));
                while !has_ended.load(Relaxed) {
                    let _ = fs::rename(&data, &aside);
                    let _ = fs::rename(&link, &data);
                    let _ = fs::rename(&data, &link);
                    let _ = fs::rename(&aside, &data);
                }
            });
            // The folder of a dev shell is not mounted, so nothing else would notice this.
            let request = Request {
                current: &host.path("main"),
                added: &[],
                other_worktrees: false,
                home: &host.path(""),
                own: &[],
                states: &[],
                own_states: Path::new(NOWHERE),
            };
            let folders = find_outside(&[], &request, &git).unwrap();
            for _ in 0..20_000 {
                // It can also have the name that the other thread gives it in between.
                let found = folders.usable(&data, None);
                wrong += usize::from(found.is_ok_and(|found| found == secret));
            }
            let start = std::time::Instant::now();
            while reached < 50 && start.elapsed().as_secs() < 20 {
                let request = Request {
                    current: &host.path("main"),
                    added: &added,
                    other_worktrees: false,
                    home: &host.path(""),
                    own: &[],
                    states: &[],
                    own_states: Path::new(NOWHERE),
                };
                let Ok(folders) = find_outside(&[], &request, &git) else {
                    continue;
                };
                let is_secret =
                    |rule: &Rule| matches!(rule, Rule::Mount(mount) if mount.source == secret);
                if folders.rules.iter().any(is_secret) {
                    reached += 1;
                    // The right moment is short.
                    for _ in 0..50 {
                        let result = folders.check_added(&added, Some(&host.path("state")));
                        wrong += usize::from(result.is_ok());
                    }
                }
            }
            has_ended.store(true, Relaxed);
        });
        assert_eq!(wrong, 0, "of {reached}");
        assert!(reached > 0);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_second_path_to_a_file_is_refused() {
        let host = Host::new();
        fs::write(host.path("own"), "").unwrap();
        let folders = host.find("main", &[], true).unwrap();
        let state = host.path("state");
        for start in ["/System/Volumes/Data", "/system/volumes/data", "/.nofollow"] {
            for file in ["main/file", "own", "missing"] {
                let path = host.path(file);
                let path = PathBuf::from(format!("{start}{}", path.display()));
                // On some volumes, macOS turns it into the usual path.
                if real(&path) == host.path(file) {
                    continue;
                }
                assert!(
                    folders.follow(&path, Some(&state)).is_err(),
                    "{}",
                    path.display()
                );
                assert!(folders.check_out_of_reach(&path, Some(&state)).is_err());
                // Also if only a link leads there
                let link = host.path("link");
                symlink(&path, &link).unwrap();
                assert!(
                    folders.follow(&link, Some(&state)).is_err(),
                    "{}",
                    path.display()
                );
                fs::remove_file(link).unwrap();
            }
        }
    }

    #[test]
    fn a_folder_that_makes_another_one_writable_is_named() {
        let host = Host::new();
        fs::create_dir_all(host.path("own/in")).unwrap();
        let added = |path: &str, read_only, origin: Option<&str>| Added {
            path: host.path(path),
            read_only,
            origin: origin.map(ToOwned::to_owned),
        };
        let added = [
            added("own/in", true, None),
            added("own", true, Some("the mount 'a'")),
            added("own", false, Some("the mount 'b'")),
        ];
        let request = Request {
            current: &host.path("main"),
            added: &added,
            other_worktrees: true,
            home: &host.path(""),
            own: &[],
            states: &[],
            own_states: Path::new(NOWHERE),
        };
        let error = find_outside(&[], &request, &Git::new("false".into())).unwrap_err();
        let error = format!("{error:#}");
        assert!(
            error.contains("has to be writable for the mount 'b'"),
            "{error}"
        );
        let added = [Added {
            path: host.path("main"),
            ..added[1].clone()
        }];
        let request = Request {
            added: &added,
            ..request
        };
        let error = find_outside(&[], &request, &Git::new("false".into())).unwrap_err();
        assert!(
            format!("{error:#}").ends_with("main has to be writable"),
            "{error:#}"
        );
    }

    #[test]
    fn messages_say_where_a_folder_was_asked_for() {
        let host = Host::new();
        for (path, reason) in [
            ("main/sub", "cannot be read-only"),
            ("missing", "cannot add"),
        ] {
            let added = [Added {
                path: host.path(path),
                read_only: true,
                origin: Some("the mount 'a'".to_owned()),
            }];
            let request = Request {
                current: &host.path("main"),
                added: &added,
                other_worktrees: true,
                home: &host.path(""),
                own: &[],
                states: &[],
                own_states: Path::new(NOWHERE),
            };
            let error = find_outside(&[], &request, &Git::new("false".into())).unwrap_err();
            let error = format!("{error:#}");
            assert!(error.contains("cannot use the mount 'a': "), "{error}");
            assert!(error.contains(reason), "{error}");
        }
    }

    #[test]
    fn unconfirmed_git_data_has_to_be_allowed() {
        let host = Host::new();
        let dot_git = format!("gitdir: {}", host.path("main/.git").display());
        fs::write(host.path("data/.git"), dot_git).unwrap();
        for (current, added) in [("data", &[] as &[&str]), ("tree", &["data"])] {
            let message = host.error(current, added);
            assert!(message.contains("does not refer back"), "{message}");
        }
        // Reading files works without Git.
        let mounts = host.mounts("main", &["data:ro"]).unwrap();
        assert_eq!(mounts, ["data", "main w", "tree"]);
        let mounts = host.mounts("data", &["main/.git"]).unwrap();
        assert_eq!(mounts, ["data w", "main", "main/.git w", "tree"]);
    }

    #[test]
    fn some_folders_are_never_shared() {
        let host = Host::new();
        assert!(host.error("", &[]).contains("whole home folder"));
        assert!(host.error("data", &["../.."]).contains("whole home folder"));
        assert!(host.error("data", &["missing"]).contains("cannot add"));
        assert!(
            host.error("data", &["main/.git/HEAD"])
                .contains("is not a folder")
        );
        fs::create_dir_all(host.path(".cache/hotdesk/runs")).unwrap();
        fs::create_dir_all(host.path(".local/state")).unwrap();
        for folder in [".cache", ".cache/hotdesk/runs:ro", ".local/state:ro"] {
            assert!(host.error("data", &[folder]).contains("its own data"));
        }

        let limits = Limits {
            system: SYSTEM,
            home: "/Users/me".into(),
            own: vec!["/Users/me/.cache/hotdesk".into()],
        };
        for folder in [
            "/",
            "/Users",
            "/usr/share",
            "/home",
            "/home/agent",
            "/private",
            "/private/etc/ssh",
            "/private/var/db",
            "/private/var/folders",
            "/Library/Fonts",
            "/nix",
            "/System/Volumes/Data/Users/me/a",
            "/.nofollow/Users/me",
            "/.vol/1/2",
        ] {
            assert!(limits.check(Path::new(folder)).is_err(), "{folder}");
        }
        for folder in [
            "/Users/me/a",
            "/Users/other",
            "/private/tmp/a",
            "/private/var/folders/ab/cd/T/a",
            "/Users/me/Library/a",
            "/Volumes/a",
            "/opt/a",
            "/home/agent/a",
            "/home/me/a",
        ] {
            assert!(limits.check(Path::new(folder)).is_ok(), "{folder}");
        }
    }

    #[test]
    fn a_file_that_an_agent_can_change_is_refused() {
        let host = Host::new();
        for path in [
            "own/file",
            "data/file",
            "main/file",
            "main/.git/file",
            "tree/file",
            "state/file",
        ] {
            fs::create_dir_all(host.path(path).parent().unwrap()).unwrap();
            fs::write(host.path(path), "").unwrap();
        }
        // The first one leads out of the project, and the second one into it.
        symlink("../own/file", host.path("tree/out")).unwrap();
        symlink("../tree/file", host.path("own/in")).unwrap();
        symlink("../tree", host.path("own/into")).unwrap();
        let check = |current: &str, file: &str| {
            let added = [Added {
                path: host.path("data"),
                read_only: false,
                origin: None,
            }];
            let request = Request {
                current: &host.path(current),
                added: &added,
                other_worktrees: true,
                home: &host.path(""),
                own: &[&host.path(".cache/hotdesk")],
                states: &[],
                own_states: Path::new(NOWHERE),
            };
            let folders = find_outside(&[], &request, &Git::new("false".into())).unwrap();
            folders.check_out_of_reach(&host.path(file), Some(&host.path("state")))
        };
        for current in ["main", "tree"] {
            check(current, "own/file").unwrap();
            check(current, "own/missing").unwrap();
            for file in [
                "main/file",
                "main/.git/file",
                "tree/file",
                "tree/out",
                "own/in",
                "data/file",
                "state/file",
                "main/missing/file",
                "own/into/missing",
            ] {
                assert!(check(current, file).is_err(), "{current}: {file}");
            }
        }
        // Only from outside of the repository
        check("own", "tree/file").unwrap();
        assert!(check("own", "own/file").is_err());
    }

    #[test]
    fn a_home_folder_in_git_does_not_become_the_project() {
        let host = Host::new();
        fs::create_dir(host.path(".git")).unwrap();
        assert_eq!(host.mounts("data/sub", &[]).unwrap(), ["data/sub w"]);
    }
}
