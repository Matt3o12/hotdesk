//! What a VM receives from the host, as a few generic rules.
//!
//! Parts of hotdesk that know a certain tool only produce rules. [`Plan::new`] combines the rules
//! of all of them and refuses what cannot work or would not be safe.

mod script;

use std::{
    collections::HashSet,
    ffi::OsString,
    path::{Component, Path, PathBuf},
};

use anyhow::{Result, bail, ensure};
use unicode_normalization::UnicodeNormalization;

pub use crate::script::{line, quote};

/// The user in the VM, and their home folder.
pub const USER: &str = "agent";
pub const HOME: &str = "/home/agent";

/// Every device makes the start slower, and platforms have a limit. This leaves enough for folders that somebody has asked
/// for.
pub const MAX_APART: usize = 10;

/// Each folder needs an open file. On macOS, the process of the VM can only have 256 when it starts, and this leaves enough
/// for everything else.
const MAX_TOGETHER: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    Mount(Mount),
    File(File),
    /// The VM sees this instead of a file in a mounted folder. The host's file stays as it is.
    Cover(File),
    /// An empty file at this place, if the VM does not see the folder around it.
    Placeholder(PathBuf),
    Link(Link),
    Cache(Cache),
    ServiceData(ServiceData),
    /// An environment variable. The SSH server in the VM sets it, so it cannot be one that this decides about itself, such as
    /// `HOME`.
    Variable(String, OsString),
    /// A part of a shell script for the VM's root. It runs before the agent starts, after everything else is
    /// in place. If a command fails, the session does not start. The user sees what it writes to
    /// standard error. See [`line`] for what comes from outside.
    Script(String),
    Finish(Finish),
}

/// A folder that both sides see live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    /// The folder on the host. It must not contain links, or it cannot be compared with others.
    pub source: PathBuf,
    /// Where it appears in the VM.
    pub target: PathBuf,
    pub access: Access,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Access {
    Writable,
    /// The host refuses writes, whatever the VM does. If this is not possible, the plan fails.
    ReadOnly,
    /// The VM has to see it, but nobody minds if another rule makes it writable.
    Readable,
    /// Also read-only, but nobody has asked for this folder. It gives way if a writable folder
    /// contains it, or if there are too many.
    ///
    /// Either all of these are `together` on one device, or each one has its own. Then only a few are possible.
    Optional {
        together: bool,
    },
}

/// Written into the VM at the start. Below the home folder, it belongs to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub target: PathBuf,
    pub content: Vec<u8>,
    pub executable: bool,
}

impl File {
    /// A file that is no program.
    pub fn new(target: impl Into<PathBuf>, content: impl Into<Vec<u8>>) -> Self {
        Self {
            target: target.into(),
            content: content.into(),
            executable: false,
        }
    }
}

/// Makes a folder available under a second path in the VM.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub path: PathBuf,
    pub destination: PathBuf,
}

/// A folder that only VMs see, and that later ones get again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cache {
    /// Tells it apart from the other ones.
    pub name: String,
    /// Says who shares it. Caches with the same key are on one disk.
    pub key: String,
    /// Where it appears in the VM.
    pub target: PathBuf,
    /// The home folder or the project, whichever contains the target. No other mounted folder may do that.
    pub within: PathBuf,
    /// The extension that adds it. The user has not written it then, and may not know it.
    pub extension: Option<&'static str>,
    /// Otherwise, the file that lists it, for messages
    pub file: Option<String>,
}

/// The key of caches of a worktree that new worktrees start with a copy of. They need a disk of their own, because it is
/// copied as a whole. Nobody can write this key into a file.
pub const COPIED: &str = ":worktree-copy";

/// How messages tell the caches with this key apart from the others.
pub fn key_title(key: &str) -> String {
    if key == COPIED {
        "that new worktrees get a copy of".to_owned()
    } else {
        format!("with the key '{key}'")
    }
}

/// What messages call a cache.
pub fn cache_title(name: &str, extension: Option<&str>) -> String {
    match extension {
        Some(extension) => {
            format!("the cache '{name}', which the extension [{extension}] adds,")
        }
        None => format!("the cache '{name}'"),
    }
}

/// What to do if a cache of an extension is not possible, for the end of a message.
pub fn cache_way_out(name: &str, extension: Option<&str>) -> String {
    match extension {
        Some(_) => {
            format!(". '{name} = false' under [caches] in a project file switches it off")
        }
        None => String::new(),
    }
}

/// What a service in the VM has stored, and later sessions get again. It has a disk of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceData {
    /// Tells it apart from that of other services. A short word
    pub name: &'static str,
    /// What the user calls it, as in "saving the Docker images"
    pub title: &'static str,
    /// Where the service stores everything. It belongs to root.
    pub folder: PathBuf,
    /// The names of the folders in there that later sessions get. Everything else is deleted before the service can
    /// start, whatever an earlier VM has put on the disk.
    pub kept: &'static [&'static str],
    /// A shell script for the VM's root, which runs at the end, in the folder of the service. It stops the
    /// service. If nothing worth saving has changed, it prints "unchanged". If it fails, nothing is saved, and the last
    /// line that it prints is the reason.
    pub finish: &'static str,
}

/// Something that the VM's root has to finish at the end of a session, before anything is stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finish {
    /// What the user calls it, as in "saving the results"
    pub title: &'static str,
    /// What happens without the rest of it. A sentence without its end
    pub loss: &'static str,
    /// A condition for the shell that is quick to check. Without it, nobody has to wait for the script.
    pub is_needed: &'static str,
    /// A shell script. If it prints something, the last line is the reason why it could not do everything.
    pub script: &'static str,
}

/// What is on a disk that later sessions get again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept<'a> {
    /// All caches with this key
    Caches(&'a str),
    ServiceData(&'a ServiceData),
}

impl Mount {
    /// A folder that has the same path on both sides.
    pub fn same_path(folder: &Path, access: Access) -> Self {
        Self {
            source: folder.to_owned(),
            target: folder.to_owned(),
            access,
        }
    }

    fn is_writable(&self) -> bool {
        self.access == Access::Writable
    }

    fn is_optional(&self) -> bool {
        matches!(self.access, Access::Optional { .. })
    }

    /// Whether everything in `inner` can be seen through this mount, at the same place.
    fn shows(&self, inner: &Self) -> bool {
        match (
            inner.source.strip_prefix(&self.source),
            inner.target.strip_prefix(&self.target),
        ) {
            (Ok(source), Ok(target)) => source == target,
            _ => false,
        }
    }
}

/// Rules that fit together.
#[derive(Debug, Default, Clone)]
pub struct Plan {
    /// In the order in which they have to be mounted: outer folders come first. All targets are
    /// different.
    pub mounts: Vec<Mount>,
    /// None of them is inside a mounted folder.
    pub files: Vec<File>,
    /// All of them are inside a mounted folder, and exist there.
    pub covers: Vec<File>,
    /// None of them is inside a mounted folder or below another link.
    pub links: Vec<Link>,
    /// None of them contains anything else in this plan, or another one.
    pub caches: Vec<Cache>,
    pub service_data: Vec<ServiceData>,
    pub variables: Vec<(String, OsString)>,
    /// In the order of the rules
    pub scripts: Vec<String>,
    /// In the order of the rules
    pub finishes: Vec<Finish>,
    /// Optional folders that the VM does not see, usually because there are too many.
    pub left_out: Vec<PathBuf>,
}

impl Plan {
    /// The keys of all caches, each one once.
    fn cache_keys(&self) -> Vec<&str> {
        let mut keys = Vec::new();
        for cache in &self.caches {
            if !keys.contains(&cache.key.as_str()) {
                keys.push(cache.key.as_str());
            }
        }
        keys
    }

    /// The mounts that have a device of their own, with their position.
    pub fn apart(&self) -> impl Iterator<Item = (usize, &Mount)> {
        self.positions(false)
    }

    /// The mounts that are all on one device, with their position. No other mount is around one of them, so they can come
    /// first.
    pub fn together(&self) -> impl Iterator<Item = (usize, &Mount)> {
        self.positions(true)
    }

    fn positions(&self, together: bool) -> impl Iterator<Item = (usize, &Mount)> {
        let mounts = self.mounts.iter().enumerate();
        mounts.filter(move |(_, mount)| {
            (mount.access == Access::Optional { together: true }) == together
        })
    }

    /// How many devices the mounts need
    pub fn devices(&self) -> usize {
        self.apart().count() + usize::from(self.together().next().is_some())
    }

    /// There is a disk for each of these, in this order.
    pub fn kept(&self) -> Vec<Kept<'_>> {
        let caches = self.cache_keys().into_iter().map(Kept::Caches);
        let data = self.service_data.iter().map(Kept::ServiceData);
        caches.chain(data).collect()
    }

    /// Combines rules, whatever their order is. It only decides in which order scripts run, which of several files or
    /// variables with the same name counts (the last one), and which optional folders are left out if there are too many
    /// (the last ones).
    ///
    /// Folders come first here, because they decide where files can be, and caches last, because they must not hide
    /// anything. Rules that contradict each other are an error. Only optional folders, placeholders and links give way,
    /// because nobody has asked for them.
    ///
    /// Whether a folder can be read-only depends on where it is on the host. Root in the VM could change it through a
    /// writable folder around it, wherever both are in the VM.
    pub fn new(rules: Vec<Rule>) -> Result<Self> {
        let mut plan = Self::default();
        let mut mounts = Vec::new();
        let mut files = Vec::new();
        let mut covers = Vec::new();
        let mut placeholders = Vec::new();
        let mut links = Vec::new();
        let mut caches = Vec::new();
        for rule in rules {
            match rule {
                Rule::Mount(mount) => mounts.push(mount),
                Rule::File(file) => files.push(file),
                Rule::Cover(file) => covers.push(file),
                Rule::Placeholder(path) => placeholders.push(path),
                Rule::Link(link) => links.push(link),
                Rule::Cache(cache) => caches.push(cache),
                Rule::ServiceData(data) => plan.service_data.push(data),
                Rule::Script(script) => plan.scripts.push(script),
                Rule::Finish(finish) => plan.finishes.push(finish),
                Rule::Variable(name, value) => {
                    plan.variables.retain(|(other, _)| *other != name);
                    plan.variables.push((name, value));
                }
            }
        }

        // Also those that are not mounted on their own, because another one shows them.
        let folders: Vec<_> = mounts.iter().map(|mount| mount.target.clone()).collect();
        plan.add_mounts(mounts)?;
        placeholders.retain(|path| plan.enclosing(path).is_none());
        files.extend(placeholders.into_iter().map(|path| File::new(path, [])));
        // There can be thousands, so do not compare all with each other.
        let mut targets = HashSet::new();
        files.reverse();
        files.retain(|file| targets.insert(file.target.clone()));
        files.reverse();
        for file in &files {
            if let Some(mount) = plan.enclosing(&file.target) {
                // It would change the host's folder.
                bail!(
                    "{} cannot be written, because {} is a folder of the host",
                    file.target.display(),
                    mount.target.display()
                );
            }
        }
        plan.files = files;
        for file in covers {
            ensure!(
                plan.enclosing(&file.target).is_some(),
                "{} cannot be replaced, because the VM does not see its folder",
                file.target.display()
            );
            plan.covers.retain(|other| other.target != file.target);
            plan.covers.push(file);
        }
        plan.add_links(links);
        for cache in caches {
            plan.add_cache(cache, &folders)?;
        }
        Ok(plan)
    }

    /// Fails if the cache would hide something else, or change a folder of the host other than the project.
    fn add_cache(&mut self, cache: Cache, folders: &[PathBuf]) -> Result<()> {
        let Cache {
            name,
            target,
            within,
            extension,
            ..
        } = &cache;
        let place = target.display();
        let title = cache_title(name, *extension);
        let way_out = cache_way_out(name, *extension);
        for other in &self.caches {
            ensure!(
                other.name != *name,
                "there are two caches with the name '{name}'"
            );
            if overlap(&other.target, target) {
                let own = match (other.extension, extension) {
                    (None, Some(_)) => Some(other),
                    (Some(_), None) => Some(&cache),
                    _ => None,
                };
                let own = own.map_or_else(String::new, |own| {
                    let file = own.file.as_deref().unwrap_or("the configuration");
                    format!(". Otherwise, remove '{}' in {file}", own.name)
                });
                bail!(
                    "{} and {title} cannot contain each other: {} and {place}{}{way_out}{own}",
                    cache_title(&other.name, other.extension),
                    other.target.display(),
                    cache_way_out(&other.name, other.extension)
                );
            }
        }
        let folder = folders.iter().find(|folder| {
            folder.starts_with(target)
                || (target.starts_with(folder) && !within.starts_with(folder))
        });
        let file = self.files.iter().chain(&self.covers).map(|f| &f.target);
        let link = self.links.iter().map(|link| &link.path);
        if let Some(other) =
            folder.or_else(|| file.chain(link).find(|other| overlap(other, target)))
        {
            bail!(
                "{title} cannot be at {place}, because hotdesk needs {} for something else{way_out}",
                other.display()
            );
        }
        self.caches.push(cache);
        Ok(())
    }

    /// Links only help, so those that would be in the way are left out. Inside a mounted folder,
    /// the host already resolves the path.
    fn add_links(&mut self, mut links: Vec<Link>) {
        links.sort_by(|a, b| a.path.cmp(&b.path));
        for link in links {
            let is_used = self.enclosing(&link.path).is_some()
                || self
                    .links
                    .iter()
                    .any(|other| link.path.starts_with(&other.path))
                || self
                    .mounts
                    .iter()
                    .any(|mount| mount.target.starts_with(&link.path))
                || self
                    .files
                    .iter()
                    .any(|file| file.target.starts_with(&link.path));
            if !is_used {
                self.links.push(link);
            }
        }
    }

    fn add_mounts(&mut self, mounts: Vec<Mount>) -> Result<()> {
        let (writable, others): (Vec<_>, Vec<_>) = mounts.into_iter().partition(Mount::is_writable);
        let (optional, required): (Vec<_>, Vec<_>) =
            others.into_iter().partition(Mount::is_optional);

        let mut wanted = writable.clone();
        for mount in required {
            if mount.access == Access::ReadOnly
                && let Some(outer) = writable
                    .iter()
                    .find(|outer| mount.source.starts_with(&outer.source))
            {
                // Root in the VM could write to it through the outer folder.
                bail!(
                    "{} cannot be read-only, because {} has to be writable",
                    mount.source.display(),
                    outer.source.display()
                );
            }
            wanted.push(mount);
        }
        // Outer folders first. What they already show does not have to be mounted again.
        // At the same place, writable wins.
        wanted.sort_by(|a, b| (&a.target, !a.is_writable()).cmp(&(&b.target, !b.is_writable())));
        for mount in wanted {
            if let Some(other) = self.mounts.iter().find(|m| m.target == mount.target) {
                ensure!(
                    other.source == mount.source,
                    "{} and {} cannot both be mounted at {}",
                    other.source.display(),
                    mount.source.display(),
                    mount.target.display()
                );
            } else if !self.is_visible(&mount) {
                self.mounts.push(mount);
            }
        }

        let mut count = 0_usize;
        for mount in optional {
            if self.is_visible(&mount) || self.mounts.iter().any(|m| m.target == mount.target) {
                continue;
            }
            let is_writable = writable
                .iter()
                .any(|outer| mount.source.starts_with(&outer.source));
            let max = match mount.access {
                Access::Optional { together: true } => MAX_TOGETHER,
                _ => MAX_APART,
            };
            // Another folder at this place would hide it.
            let is_hidden = (self.enclosing(&mount.target)).is_some_and(|m| !m.is_optional());
            if !is_writable && !is_hidden && count < max {
                count += 1;
                self.mounts.push(mount);
                continue;
            }
            self.left_out.push(mount.source);
        }
        self.mounts.sort_by(|a, b| a.target.cmp(&b.target));
        Ok(())
    }

    /// Whether the VM already sees the folder at the right place and with the right access.
    fn is_visible(&self, mount: &Mount) -> bool {
        self.enclosing(&mount.target).is_some_and(|outer| {
            outer.shows(mount) && (outer.is_writable() || !mount.is_writable())
        })
    }

    /// The innermost mounted folder that contains this path in the VM.
    fn enclosing(&self, target: &Path) -> Option<&Mount> {
        self.innermost(|folder| target.starts_with(folder))
    }

    /// The one with the longest target of those for which `contains` is true.
    fn innermost(&self, contains: impl Fn(&Path) -> bool) -> Option<&Mount> {
        let around = self.mounts.iter().filter(|mount| contains(&mount.target));
        around.max_by_key(|mount| mount.target.components().count())
    }

    /// Whether programs in the VM can read this file of the host anyway. The path must not contain links. One with `..`
    /// could lead out of a folder, so it never counts.
    pub fn shows(&self, file: &Path) -> bool {
        if leads_out(file) {
            return false;
        }
        let file = comparable(file);
        let files = self.covers.iter().map(|file| &file.target);
        let caches = self.caches.iter().map(|cache| &cache.target);
        let services = self.service_data.iter().map(|data| &data.folder);
        let hidden = files.chain(caches).chain(services);
        let hidden: Vec<_> = hidden.map(|path| comparable(path)).collect();
        self.mounts.iter().any(|mount| {
            let Ok(rest) = file.strip_prefix(comparable(&mount.source)) else {
                return false;
            };
            let place = comparable(&mount.target).join(rest);
            let enclosing = self.innermost(|folder| place.starts_with(comparable(folder)));
            // Something else can be there instead.
            enclosing == Some(mount) && !hidden.iter().any(|hidden| place.starts_with(hidden))
        })
    }
}

/// Whether the file is somewhere in the folder. Neither path must contain links, and a file with `..` never counts.
pub fn is_inside(file: &Path, folder: &Path) -> bool {
    !leads_out(file) && comparable(file).starts_with(comparable(folder))
}

fn leads_out(file: &Path) -> bool {
    file.components().any(|part| part == Component::ParentDir)
}

/// macOS writes letters such as `ë` in two ways, and both are the same file. Elsewhere, they are different files.
fn comparable(path: &Path) -> PathBuf {
    match path.to_str() {
        Some(path) if cfg!(target_os = "macos") => path.nfc().collect::<String>().into(),
        _ => path.to_owned(),
    }
}

/// Whether one of the two contains the other, or both are the same.
fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_in_folders() {
        let is_inside = |file: &str, folder: &str| is_inside(Path::new(file), Path::new(folder));
        assert!(is_inside("/a/b/c", "/a/b"));
        assert!(is_inside("/a", "/"));
        assert!(!is_inside("/a/bc", "/a/b"));
        assert!(!is_inside("/a/b/../c", "/a/b"));
        let (one, other) = ("/u\u{308}/a", "/\u{fc}");
        assert_eq!(is_inside(one, other), cfg!(target_os = "macos"));
    }

    fn mount(path: &str, access: Access) -> Rule {
        Rule::Mount(Mount::same_path(Path::new(path), access))
    }

    fn writable(path: &str) -> Rule {
        mount(path, Access::Writable)
    }

    fn read_only(path: &str) -> Rule {
        mount(path, Access::ReadOnly)
    }

    fn optional(path: &str) -> Rule {
        mount(path, Access::Optional { together: true })
    }

    fn marker(path: &str) -> Rule {
        Rule::Placeholder(Path::new(path).join("marker"))
    }

    fn at(source: &str, target: &str, access: Access) -> Rule {
        Rule::Mount(Mount {
            source: source.into(),
            target: target.into(),
            access,
        })
    }

    fn file(target: &str, content: &str) -> Rule {
        Rule::File(File::new(target, content))
    }

    /// The targets in their order, with a mark for writable ones.
    fn mounts(rules: Vec<Rule>) -> Vec<String> {
        let plan = Plan::new(rules).unwrap();
        let text = |m: &Mount| {
            let mark = if m.is_writable() { " w" } else { "" };
            format!("{}{mark}", m.target.display())
        };
        plan.mounts.iter().map(text).collect()
    }

    fn error(rules: Vec<Rule>) -> String {
        Plan::new(rules).unwrap_err().to_string()
    }

    #[test]
    fn a_writable_folder_inside_a_read_only_one_stays_writable() {
        for outer in [read_only("/a"), optional("/a")] {
            let rules = vec![writable("/a/b/c"), outer, writable("/ab")];
            assert_eq!(mounts(rules), ["/a", "/a/b/c w", "/ab w"]);
        }
    }

    #[test]
    fn read_only_is_refused_where_it_cannot_be_enforced() {
        let message = error(vec![writable("/a"), read_only("/a/b")]);
        assert!(message.contains("/a/b cannot be read-only"), "{message}");
        // Neither the order nor the place in the VM makes a difference.
        error(vec![writable("/a"), read_only("/a")]);
        error(vec![read_only("/a"), writable("/a")]);
        error(vec![
            at("/a", "/x", Access::Writable),
            at("/a", "/y", Access::ReadOnly),
        ]);
    }

    #[test]
    fn what_is_visible_is_not_mounted_again() {
        assert_eq!(mounts(vec![writable("/a/b"), writable("/a")]), ["/a w"]);
        assert_eq!(mounts(vec![read_only("/a/b"), read_only("/a")]), ["/a"]);
        assert_eq!(mounts(vec![optional("/a/b"), writable("/a")]), ["/a w"]);
        assert_eq!(mounts(vec![optional("/a"), optional("/a/b")]), ["/a"]);
        // Not the same folder
        assert_eq!(
            mounts(vec![
                at("/x", "/a", Access::ReadOnly),
                at("/y", "/a/b", Access::ReadOnly)
            ]),
            ["/a", "/a/b"]
        );
    }

    #[test]
    fn duplicates_are_merged() {
        let rules = vec![optional("/a"), writable("/a"), writable("/a")];
        assert_eq!(mounts(rules), ["/a w"]);
        assert_eq!(mounts(vec![optional("/a"), read_only("/a")]), ["/a"]);
        error(vec![
            at("/a", "/x", Access::Writable),
            at("/b", "/x", Access::Writable),
        ]);
    }

    #[test]
    fn a_readable_folder_gives_way_but_is_never_left_out() {
        let readable = || mount("/a", Access::Readable);
        assert_eq!(mounts(vec![readable(), writable("/a")]), ["/a w"]);
        assert_eq!(mounts(vec![read_only("/a"), readable()]), ["/a"]);
        let mut rules: Vec<_> = (0..12).map(|i| optional(&format!("/o/{i}"))).collect();
        rules.push(readable());
        assert!(mounts(rules).contains(&"/a".to_owned()));
    }

    #[test]
    fn some_folders_are_left_out_if_there_are_too_many() {
        for (together, max, devices) in [(true, 200, 21), (false, 10, 30)] {
            let folder = |i| format!("/o/{i}");
            let optional = |path: &str| mount(path, Access::Optional { together });
            let count = max + 2;
            let mut rules: Vec<_> = (0..count).map(|i| optional(&folder(i))).collect();
            rules.extend((0..20).map(|i| writable(&format!("/w/{i}"))));
            // The VM sees them anyway.
            rules.extend((0..20).map(|i| optional(&format!("/w/0/{i}"))));
            rules.extend((0..20).map(|i| marker(&format!("/w/0/{i}"))));
            rules.extend((0..count).map(|i| marker(&folder(i))));
            let plan = Plan::new(rules).unwrap();
            assert_eq!(plan.mounts.len(), max + 20);
            assert_eq!(plan.devices(), devices);
            assert_eq!(
                plan.left_out,
                [max, max + 1].map(|i| PathBuf::from(folder(i)))
            );
            let targets: Vec<_> = plan.files.iter().map(|file| &file.target).collect();
            let markers = plan.left_out.iter().map(|path| path.join("marker"));
            assert!(markers.eq(targets.into_iter().cloned()));
        }
    }

    #[test]
    fn an_optional_folder_is_in_no_other_one() {
        let plan = Plan::new(vec![
            at("/state", "/home", Access::Writable),
            optional("/home/tree"),
        ]);
        assert_eq!(plan.unwrap().left_out, [Path::new("/home/tree")]);
    }

    #[test]
    fn an_optional_folder_that_is_writable_elsewhere_is_left_out() {
        let plan = Plan::new(vec![
            at("/state", "/home/state", Access::Writable),
            optional("/state/tree"),
            marker("/state/tree"),
        ])
        .unwrap();
        assert_eq!(plan.mounts.len(), 1);
        assert_eq!(plan.files[0].target, Path::new("/state/tree/marker"));
    }

    #[test]
    fn files_never_change_a_folder_of_the_host() {
        let message = error(vec![file("/a/b", ""), read_only("/a")]);
        assert!(message.contains("/a/b cannot be written"), "{message}");
    }

    #[test]
    fn only_files_in_a_folder_of_the_host_can_be_covered() {
        let cover = || Rule::Cover(File::new("/a/b", "x"));
        let plan = Plan::new(vec![cover(), writable("/a"), cover()]).unwrap();
        assert_eq!(plan.covers.len(), 1);
        assert_eq!(plan.files, []);
        error(vec![cover()]);
    }

    #[test]
    fn links_are_never_in_the_way() {
        let link = |path: &str| {
            Rule::Link(Link {
                path: path.into(),
                destination: "/a".into(),
            })
        };
        let rules = vec![
            writable("/a/b"),
            file("/f/g", ""),
            link("/A"),
            link("/A"),
            link("/A/b"),
            link("/a"),
            link("/a/b/c"),
            link("/f"),
        ];
        let plan = Plan::new(rules).unwrap();
        let paths: Vec<_> = plan.links.iter().map(|link| &link.path).collect();
        assert_eq!(paths, [Path::new("/A")]);
    }

    #[test]
    fn the_last_file_and_variable_count() {
        let variable = |value: &str| Rule::Variable("A".into(), value.into());
        let plan = Plan::new(vec![
            file("/f", "1"),
            variable("1"),
            file("/f", "2"),
            variable("2"),
        ])
        .unwrap();
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].content, b"2");
        assert_eq!(plan.variables, [("A".to_owned(), "2".into())]);
    }

    fn cache(name: &str, target: &str) -> Rule {
        let within = if target.starts_with(HOME) { HOME } else { "/p" };
        Rule::Cache(Cache {
            name: name.into(),
            key: ":repo".into(),
            target: target.into(),
            within: within.into(),
            extension: None,
            file: None,
        })
    }

    #[test]
    fn caches_can_be_in_the_project_and_in_the_home_folder() {
        for project in [
            vec![writable("/p")],
            // Shown by a larger folder, or inside one
            vec![writable("/p"), writable("/")],
            vec![writable("/p"), optional("/")],
        ] {
            let caches = [cache("a", "/home/agent/.a/b"), cache("b", "/p/rust/target")];
            let plan = Plan::new([caches.to_vec(), project].concat()).unwrap();
            assert_eq!(plan.caches.len(), 2);
        }
    }

    #[test]
    fn caches_hide_nothing() {
        let state = || at("/state", "/home/agent/.state", Access::Writable);
        let link = || {
            Rule::Link(Link {
                path: "/home/agent/link".into(),
                destination: "/p".into(),
            })
        };
        for target in [
            // The same as a folder, around it and inside
            "/home/agent/.state",
            "/home/agent/.state/a",
            "/p/tree",
            "/p/tree/target",
            "/p/trees",
            "/p/trees/a/target",
            // Files and links
            "/home/agent/.config",
            "/home/agent/.config/file",
            "/home/agent/link/target",
            "/p/settings",
        ] {
            let message = error(vec![
                state(),
                writable("/p"),
                // Already visible, but still something of its own
                optional("/p/tree"),
                writable("/p/trees/a"),
                file("/home/agent/.config/file", ""),
                Rule::Cover(File::new("/p/settings/file", "")),
                link(),
                cache("a", target),
            ]);
            assert!(message.contains("the cache 'a' cannot be at"), "{message}");
        }
    }

    #[test]
    fn caches_do_not_contain_each_other() {
        for (a, b) in [("/p/a", "/p/a/b"), ("/p/a/b", "/p/a"), ("/p/a", "/p/a")] {
            let message = error(vec![writable("/p"), cache("a", a), cache("b", b)]);
            assert!(message.contains("cannot contain each other"), "{message}");
        }
        let message = error(vec![writable("/p"), cache("a", "/p/a"), cache("a", "/p/b")]);
        assert!(message.contains("two caches"), "{message}");
        assert!(
            Plan::new(vec![
                writable("/p"),
                cache("a", "/p/a"),
                cache("b", "/p/ab")
            ])
            .is_ok()
        );
    }

    #[test]
    fn a_cache_of_an_extension_can_be_switched_off() {
        let added = || {
            let Rule::Cache(cache) = cache("added", "/p/target") else {
                unreachable!()
            };
            let extension = Some("tool");
            Rule::Cache(Cache { extension, ..cache })
        };
        let own = || {
            let Rule::Cache(cache) = cache("own", "/p/target/a") else {
                unreachable!()
            };
            let file = Some("/config".to_owned());
            Rule::Cache(Cache { file, ..cache })
        };
        for (rules, is_own) in [
            (vec![added(), writable("/p/target/b")], false),
            (vec![added(), own()], true),
            (vec![own(), added()], true),
        ] {
            let message = error([vec![writable("/p")], rules].concat());
            for part in [
                "'added', which the extension [tool] adds,",
                "'added = false' under [caches] in a project file",
            ] {
                assert!(message.contains(part), "{message}");
            }
            assert_eq!(
                message.ends_with("remove 'own' in /config"),
                is_own,
                "{message}"
            );
        }
    }

    #[test]
    fn which_files_the_vm_sees() {
        let plan = Plan::new(vec![
            writable("/work/project"),
            at("/other/library", "/work/project/library", Access::ReadOnly),
            Rule::Cover(File::new("/work/project/.config", "")),
            Rule::Cache(Cache {
                name: "target".to_owned(),
                key: "key".to_owned(),
                target: "/work/project/target".into(),
                within: "/work/project".into(),
                extension: None,
                file: None,
            }),
        ])
        .unwrap();
        for (file, expected) in [
            ("/work/project/a.pdf", true),
            ("/work/project/folder/a.pdf", true),
            ("/other/library/a.pdf", true),
            ("/work/a.pdf", false),
            ("/work/project-2/a.pdf", false),
            ("/work/project/../a.pdf", false),
            ("/work/project/folder/../a.pdf", false),
            ("/other/a.pdf", false),
            // The VM sees something else there.
            ("/work/project/library/a.pdf", false),
            ("/work/project/.config", false),
            ("/work/project/target/a.pdf", false),
        ] {
            assert_eq!(plan.shows(Path::new(file)), expected, "{file}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn both_ways_to_write_a_letter_are_the_same_file() {
        let (one, two) = ("/work/t\u{eb}st", "/work/te\u{308}st");
        for (folder, file) in [(one, two), (two, one)] {
            let hidden = format!("{folder}/\u{eb}");
            let plan = Plan::new(vec![writable(folder), Rule::Cover(File::new(hidden, ""))]);
            let plan = plan.unwrap();
            assert!(plan.shows(&Path::new(file).join("a.pdf")));
            assert!(!plan.shows(&Path::new(file).join("e\u{308}")));
        }
    }
}
