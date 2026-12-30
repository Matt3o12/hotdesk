//! The commands to look after everything on the host that can be created again.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    io::{Write, stdout},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, ensure};
use hotdesk_dev_shell::Choice;
use hotdesk_folders::real;
use hotdesk_notice::{notice, printable, size};
use hotdesk_storage::{Deleted, Item, Kind, Reason, Shared, Storage};
use hotdesk_stored::{Owner, is_gone};

use crate::{
    accept::short,
    agent,
    caches::caches_in,
    cli::{Only, Part, SHELL, StorageAction},
    list::table,
    owners::{Lists, folder_or_current, is_worktree, known, of_folder},
    projects::{Leftovers, identity},
    question::with_terminal,
    settings::Settings,
    state,
};

/// How long something stays without being used if the user does not say it
const UNUSED: Duration = Duration::from_hours(90 * 24);

/// Runs a command that shows or deletes something. Without one, shows everything.
pub fn command(action: Option<&StorageAction>, settings: &Settings) -> Result<()> {
    match action {
        None | Some(StorageAction::List) => list(settings),
        Some(StorageAction::Delete { part, key, profile }) => {
            let owner = match (key, profile) {
                (Some(key), _) => Some(Owner::Key(key.clone())),
                (None, Some(name)) => Some(Owner::Profile(name.clone())),
                (None, None) => None,
            };
            delete(part, owner.as_ref(), settings)
        }
        Some(StorageAction::Cleanup {
            part,
            unused_for,
            force,
        }) => cleanup(part, unused_for.duration(), *force, settings),
    }
}

fn storage(settings: &Settings) -> Storage<'_> {
    let Settings { cache, image, .. } = settings;
    Storage {
        shells: hotdesk_shell_disk::store(cache),
        caches: caches_in(cache),
        images: hotdesk_session::template(cache, image, &settings.tools.resize2fs),
        systems: cache.clone(),
        agents: agent::all(cache),
    }
}

/// What the user sees as one: a project with all of its worktrees, or everybody who shares caches
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Project(PathBuf),
    Key(String),
    Profile(String),
    /// All projects with a dev shell from this flake
    Address(String),
}

impl Group {
    fn of(owner: &Owner) -> Self {
        match owner {
            Owner::Key(key) => Self::Key(key.clone()),
            Owner::Profile(name) => Self::Profile(name.clone()),
            Owner::Address(address) => Self::Address(address.clone()),
            Owner::Project(project)
            | Owner::Worktree { project, .. }
            | Owner::Service { project, .. } => Self::Project(project.clone()),
        }
    }

    /// `home` must be free of links, like the paths of projects.
    fn name(&self, home: &Path) -> String {
        match self {
            Self::Project(project) => short(project, home),
            Self::Key(key) => format!("key {}", printable(key)),
            Self::Profile(name) if name == SHELL => {
                format!("profile {name}  (shells without a profile)")
            }
            Self::Profile(name) => format!("profile {}", printable(name)),
            Self::Address(address) => printable(address),
        }
    }
}

/// One line of the list
#[derive(Debug, Default)]
struct Row {
    /// By kind
    space: BTreeMap<Kind, u64>,
    states: Option<u64>,
    used: Option<SystemTime>,
    is_used: bool,
}

impl Row {
    fn total(&self) -> u64 {
        self.space.values().sum::<u64>() + self.states.unwrap_or_default()
    }

    fn last_used(&self) -> String {
        match self.used {
            _ if self.is_used => "in use".to_owned(),
            Some(used) => match days(used.elapsed().unwrap_or_default()) {
                0 => "today".to_owned(),
                1 => "1 day ago".to_owned(),
                days => format!("{days} days ago"),
            },
            None => NONE.to_owned(),
        }
    }
}

const NONE: &str = "-";

fn days(time: Duration) -> u64 {
    time.as_secs() / (24 * 60 * 60)
}

fn list(settings: &Settings) -> Result<()> {
    let storage = storage(settings);
    let items = storage.list()?;
    let mut rows = BTreeMap::<Group, Row>::new();
    for item in items.iter().filter(|item| item.space > 0) {
        let row = rows.entry(Group::of(&item.owner)).or_default();
        *row.space.entry(item.kind).or_default() += item.space;
        row.used = row.used.max(Some(item.used));
    }
    for found in state::states(settings).list()? {
        let row = rows.entry(Group::of(&found.place.owner)).or_default();
        *row.states.get_or_insert(0) += found.size.bytes;
        row.is_used |= found.is_used;
    }
    // A session can also have nothing to save.
    for item in items.iter().filter(|item| item.is_used) {
        if let Some(row) = rows.get_mut(&Group::of(&item.owner)) {
            row.is_used = true;
        }
    }
    let (images, agents) = storage.shared_space()?;
    let total = rows.values().map(Row::total).sum::<u64>() + images + agents;
    if rows.is_empty() && total == 0 {
        notice("nothing is stored");
        return Ok(());
    }

    let home = real(&settings.home);
    let mut rows: Vec<_> = rows.into_iter().collect();
    rows.sort_by_key(|(_, row)| std::cmp::Reverse(row.total()));
    let mut lines = vec![
        [
            "TOTAL",
            "DEV SHELLS",
            "CACHES",
            "DOCKER",
            "NIX BUILDS",
            "STATES",
            "LAST USED",
            "",
        ]
        .map(ToOwned::to_owned),
    ];
    for (group, row) in &rows {
        let of = |kind| row.space.get(&kind).copied();
        let cell = |space: Option<u64>| space.map_or_else(|| NONE.to_owned(), size);
        let mut name = group.name(&home);
        if matches!(group, Group::Project(project) if is_gone(project)) {
            name.push_str("  (no longer exists)");
        }
        lines.push([
            size(row.total()),
            cell(of(Kind::DevShells)),
            cell(of(Kind::Caches)),
            cell(of(Kind::Docker)),
            cell(of(Kind::NixBuilds)),
            cell(row.states),
            row.last_used(),
            name,
        ]);
    }
    let shared = [("system images", images), ("agents", agents)];
    let shared = shared.map(|(name, space)| (name, size(space), space));
    let width = lines.iter().map(|[total, ..]| total.len());
    let width = width.chain(shared.iter().map(|(_, text, _)| text.len()));
    let width = width.max().unwrap_or_default();
    if let Some([total, ..]) = lines.first_mut() {
        *total = format!("{total:>width$}");
    }
    let mut text = table(&lines, 0..6);
    for (name, space, _) in shared.iter().filter(|(_, _, space)| *space > 0) {
        let _ = writeln!(text, "{space:>width$}  {name}");
    }
    stdout().write_all(text.as_bytes())?;

    let stale = Stale::find(&storage, items, UNUSED, true)?;
    let hint = match stale.space() {
        0 => String::new(),
        space => format!(". 'hotdesk storage cleanup' can free up to {}", size(space)),
    };
    notice(format!("up to {}{hint}", size(total)));
    Ok(())
}

fn is_only(only: Option<Only>, kind: Kind) -> bool {
    only.is_none_or(|only| {
        kind == match only {
            Only::DevShells => Kind::DevShells,
            Only::Caches => Kind::Caches,
            Only::Docker => Kind::Docker,
            Only::NixBuilds => Kind::NixBuilds,
        }
    })
}

/// What belongs to the project with this folder, see [`of_folder`]
fn of_project(items: &[Item], folder: &Path, home: &Path) -> Result<Vec<Item>> {
    of_folder(
        folder,
        home,
        &|matches| Ok(items.iter().any(|item| matches(&item.owner))),
        &|matches| {
            let items = items.iter().filter(|item| matches(&item.owner));
            Ok(items.cloned().collect())
        },
    )
}

/// The address of a flake that the user has written instead of a folder, with the same rules as for a dev shell
fn address(project: Option<&Path>) -> Result<Option<Owner>> {
    let choice = project.and_then(Path::to_str).map(str::parse);
    let Some(Ok(Choice::Remote { address, name })) = choice else {
        return Ok(None);
    };
    ensure!(
        name.is_none(),
        "all dev shells from {address} belong together. Leave out what comes after '#'"
    );
    Ok(Some(Owner::Address(address)))
}

/// Deletes what is stored for a project, or for an owner that is none.
fn delete(part: &Part, owner: Option<&Owner>, settings: &Settings) -> Result<()> {
    let storage = storage(settings);
    let mut items = storage.list()?;
    let home = real(&settings.home);
    let address = address(part.project.as_deref())?;
    let name = if let Some(owner) = owner.or(address.as_ref()) {
        items.retain(|item| item.owner == *owner);
        Group::of(owner).name(&home)
    } else {
        let folder = folder_or_current(part.project.as_deref())?;
        items = of_project(&items, &folder, &settings.home)?;
        match items.first() {
            Some(first) if !items.iter().all(|item| is_worktree(&item.owner, &folder)) => {
                Group::of(&first.owner).name(&home)
            }
            Some(_) => format!("the worktree {}", short(&folder, &home)),
            None => short(&folder, &home),
        }
    };
    items.retain(|item| is_only(part.only, item.kind));
    ensure!(
        items.iter().any(Item::matters),
        nothing_stored(
            if part.only.is_some() {
                " of this kind"
            } else {
                ""
            },
            &name
        )
    );
    let what = kinds(items.iter().filter(|item| item.matters()));
    if part.dry_run {
        let space = size(items.iter().map(|item| item.space).sum());
        writeln!(stdout(), "{space}  {name}  {what}")?;
        notice(format!(
            "nothing was deleted. Without --dry-run, this can free up to {space}"
        ));
        return Ok(());
    }
    let deleted = storage.delete(&items)?;
    let is_busy = !deleted.busy.is_empty();
    mention_busy(&deleted, &home);
    items.retain(|item| !is_busy || item.kind != Kind::DevShells);
    // Whoever wants to get rid of something must not take this for a success.
    ensure!(
        items.iter().any(Item::matters),
        "nothing was deleted. Try again when the dev shell is ready"
    );
    let what = kinds(items.iter().filter(|item| item.matters()));
    notice(format!(
        "deleted for {name}: {what} (up to {})",
        size(deleted.space)
    ));
    Ok(())
}

fn nothing_stored(kind: &str, name: &str) -> String {
    format!("there is nothing{kind} stored for {name}. 'hotdesk storage' lists what exists")
}

fn mention_busy(deleted: &Deleted, home: &Path) {
    for owner in &deleted.busy {
        notice(format!(
            "a dev shell of {} is being prepared, so its dev shells were not deleted",
            Group::of(owner).name(home)
        ));
    }
}

/// Which kinds there are, in words
fn kinds<'a>(items: impl Iterator<Item = &'a Item>) -> String {
    let mut kinds: Vec<_> = items.map(|item| item.kind).collect();
    kinds.sort();
    kinds.dedup();
    let names = kinds.iter().map(|kind| match kind {
        Kind::DevShells => "dev shells",
        Kind::Caches => "caches",
        Kind::Docker => "Docker",
        Kind::NixBuilds => "Nix builds",
    });
    names.collect::<Vec<_>>().join(", ")
}

/// What nobody probably needs any more
struct Stale {
    items: Vec<(Item, Reason)>,
    shared: Shared,
}

impl Stale {
    /// Looks at these items, and at system images and agents if `has_shared` is true.
    fn find(
        storage: &Storage,
        items: Vec<Item>,
        limit: Duration,
        has_shared: bool,
    ) -> Result<Self> {
        let items = items.into_iter().filter(Item::matters);
        let items = items.filter_map(|item| {
            let reason = item.reason(limit)?;
            Some((item, reason))
        });
        Ok(Self {
            items: items.collect(),
            shared: if has_shared {
                storage.unused_shared(limit)?
            } else {
                Shared::default()
            },
        })
    }

    fn space(&self) -> u64 {
        let items = self.items.iter().map(|(item, _)| item.space);
        items.sum::<u64>() + self.shared.image_space() + self.shared.agent_space()
    }

    /// One line for everything of a project with the same reason, and the largest ones first: the space, whose it is,
    /// what it is, and why it can go
    fn lines(&self, home: &Path) -> Vec<[String; 4]> {
        let mut groups = BTreeMap::<_, Vec<(&Item, &Reason)>>::new();
        for (item, reason) in &self.items {
            // How long something was not used is different for everything.
            let same = match reason {
                Reason::Unused(_) => Reason::Unused(Duration::ZERO),
                other => other.clone(),
            };
            let group = groups.entry((Group::of(&item.owner), same)).or_default();
            group.push((item, reason));
        }
        let mut lines = Vec::new();
        let mut lists = Lists::new();
        for ((group, _), items) in groups {
            let space = items.iter().map(|(item, _)| item.space).sum::<u64>();
            // All of it was not used for at least this long.
            let Some(reason) = items.iter().map(|(_, reason)| *reason).min() else {
                continue;
            };
            let reason = match reason {
                Reason::Project => "the folder no longer exists".to_owned(),
                Reason::Worktree(folder) => {
                    let known = items
                        .first()
                        .map(|(item, _)| known(&item.owner, folder, &mut lists));
                    let known = known.unwrap_or_default();
                    format!(
                        "the worktree {} no longer exists{known}",
                        short(folder, home)
                    )
                }
                Reason::Unused(time) => match days(*time) {
                    1 => "unused for 1 day".to_owned(),
                    days => format!("unused for {days} days"),
                },
            };
            let what = kinds(items.iter().map(|(item, _)| *item));
            lines.push((space, group.name(home), what, reason));
        }
        for (name, space) in [
            ("system images", self.shared.image_space()),
            ("agents", self.shared.agent_space()),
        ] {
            if space > 0 {
                let what = "older versions".to_owned();
                lines.push((space, name.to_owned(), what, "unused".to_owned()));
            }
        }
        lines.sort_by_key(|(space, ..)| std::cmp::Reverse(*space));
        let lines = lines.into_iter();
        lines
            .map(|(space, name, what, reason)| [size(space), name, what, reason])
            .collect()
    }
}

/// Deletes what nobody probably needs any more, after a question.
fn cleanup(part: &Part, limit: Duration, is_forced: bool, settings: &Settings) -> Result<()> {
    let storage = storage(settings);
    let home = real(&settings.home);
    let mut items = storage.list()?;
    let mut project = None;
    // What the user has named, if it does not exist or nobody can say that
    let mut missing = None;
    let address = address(part.project.as_deref())?;
    if let Some(address) = &address {
        items.retain(|item| item.owner == *address);
        missing = Some(Group::of(address).name(&home));
    } else if let Some(folder) = &part.project {
        let folder = folder_or_current(Some(folder))?;
        items = of_project(&items, &folder, &settings.home)?;
        project = Some(if folder.exists() {
            identity(&folder, &settings.home)?
        } else {
            missing = Some(short(&folder, &home));
            folder
        });
    }
    let is_stored = items.iter().any(Item::matters);
    items.retain(|item| is_only(part.only, item.kind));
    // Nothing else belongs to an address.
    let has_answers = part.only.is_none() && address.is_none();
    let is_all = part.only.is_none() && part.project.is_none();
    let stale = Stale::find(&storage, items, limit, is_all)?;
    let answers = if has_answers {
        Leftovers::find(settings, project.as_deref())?
    } else {
        Leftovers::default()
    };
    if let Some(name) = missing {
        // Probably a mistake
        ensure!(is_stored || answers.len() > 0, nothing_stored("", &name));
    }

    let mut lines = stale.lines(&home);
    let answer = |folder: &Path, what: String| {
        let reason = "the folder no longer exists".to_owned();
        [NONE.to_owned(), short(folder, &home), what, reason]
    };
    lines.extend(
        answers
            .groups
            .iter()
            .map(|(folder, group)| answer(folder, format!("project group {}", printable(group)))),
    );
    let files = answers.files.iter();
    lines.extend(files.map(|folder| answer(folder, "accepted project files".to_owned())));
    stdout().write_all(table(&lines, 0..1).as_bytes())?;
    if is_all {
        mention_states(settings)?;
    }
    if lines.is_empty() {
        notice("there is nothing to clean up");
        return Ok(());
    }

    let space = stale.space();
    let freeing = match space {
        0 => String::new(),
        space => format!(" and free up to {}", size(space)),
    };
    if part.dry_run {
        notice(format!(
            "nothing was deleted. Without --dry-run, hotdesk asks whether it should delete this{freeing}"
        ));
        return Ok(());
    }
    if !is_forced {
        let question = format!("Delete this{freeing}?");
        let is_sure = with_terminal(|terminal| terminal.confirm(&question)).context(
            "nothing was deleted, because hotdesk asks before that and needs a terminal. --force deletes this without a \
             question",
        )??;
        if !is_sure {
            notice("nothing was deleted");
            return Ok(());
        }
    }
    let items: Vec<_> = stale.items.into_iter().map(|(item, _)| item).collect();
    let deleted = storage.delete_unused(&items, &stale.shared)?;
    answers.forget(settings)?;
    mention_busy(&deleted, &home);
    notice(format!("deleted (up to {})", size(deleted.space)));
    Ok(())
}

/// The user could believe that nothing is left.
fn mention_states(settings: &Settings) -> Result<()> {
    let places = state::states(settings).places()?.into_iter();
    let owners = places.map(|place| place.owner);
    let gone = owners
        .filter(|owner| owner.missing().is_some())
        .map(|owner| match owner {
            Owner::Worktree { folder, .. } => folder,
            owner => owner.project().unwrap_or(Path::new("")).to_owned(),
        });
    let mut gone: Vec<_> = gone.collect();
    gone.sort();
    gone.dedup();
    let folders = match gone.len() {
        0 => return Ok(()),
        1 => "1 folder that no longer exists".to_owned(),
        count => format!("{count} folders that no longer exist"),
    };
    notice(format!(
        "the states of {folders} stay. 'hotdesk state' shows them"
    ));
    Ok(())
}

/// What is left of folders that no longer exist: the space that it takes at most, and how many answers there are
pub fn left_behind(settings: &Settings) -> Result<(u64, usize)> {
    let items = storage(settings).list()?.into_iter();
    let gone = items.filter(|item| !item.is_used && item.owner.missing().is_some());
    let space = gone.map(|item| item.space).sum();
    Ok((space, Leftovers::find(settings, None)?.len()))
}
