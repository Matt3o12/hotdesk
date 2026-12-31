//! Whether a profile may start here, and the commands for the groups of projects.

use std::{
    collections::BTreeMap,
    env,
    io::{Write, stdout},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use hotdesk_accepted::Answer;
use hotdesk_config::Limits;
use hotdesk_dev_shell::Choice;
use hotdesk_folders::{Folders, real};
use hotdesk_notice::{notice, printable};
use hotdesk_projects::{Answers, Groups, Project, Reason, Verdict, verdict};
use hotdesk_repository::{Git, Repository};
use hotdesk_stored::is_gone;

use crate::{
    accept::accepted,
    cli::ProjectsAction,
    configuration::{Configuration, GroupFolders},
    question::with_terminal,
    settings::Settings,
};

/// The folder that the user means, without links. Without one, the current folder
pub fn folder_or_current(folder: Option<&Path>) -> Result<PathBuf> {
    let folder = match folder {
        Some(folder) => std::path::absolute(folder)?,
        None => env::current_dir().context("cannot use the current folder")?,
    };
    Ok(real(&folder))
}

/// The project that contains the current folder
pub fn current(home: &Path) -> Result<PathBuf> {
    Ok(root(&folder_or_current(None)?, home).to_owned())
}

/// Stands for the project that contains this folder in everything that hotdesk keeps for it.
pub fn identity(folder: &Path, home: &Path) -> Result<PathBuf> {
    let root = root(folder, home);
    let repository = Repository::open(root)?;
    let identity = repository.as_ref().map_or(root, Repository::main_worktree);
    Ok(identity.to_owned())
}

/// Whether this folder, which must be free of links, is a project itself, and not only a part of one.
pub fn is_root(folder: &Path, home: &Path) -> bool {
    root(folder, home) == folder
}

/// Whether this folder exists and is a worktree of the repository, which has the path of its main worktree.
pub fn is_worktree(folder: &Path, repository: &Path, home: &Path) -> bool {
    is_root(folder, home) && identity(folder, home).is_ok_and(|other| other == repository)
}

/// The folder must be free of links.
pub fn root<'a>(folder: &'a Path, home: &Path) -> &'a Path {
    hotdesk_repository::project(folder, &real(home))
}

/// Why a session has to do with a folder.
#[derive(Clone, Copy)]
enum Use {
    Project,
    /// The VM does not get the other worktrees, but their commits, which are in the Git folder that they share.
    Added,
    /// The VM only gets a copy of the files that belong to the flake, without the Git folder.
    DevShell,
}

/// Finds everything that a session in this folder has to do with. It must be free of links.
fn project(folder: &Path, home: &Path, git: &Git, used: Use) -> Result<Project> {
    let root = root(folder, home);
    // The main worktree first, because its answer can make other questions superfluous.
    let mut folders = Vec::new();
    let mut covering = vec![root.to_owned()];
    let mut others = Vec::new();
    if let Some(repository) = Repository::open(root)? {
        let main = repository.main_worktree().to_owned();
        let owner = owner(&repository.common_dir).to_owned();
        if repository.is_confirmed(git)? {
            covering.extend([main.clone(), owner.clone()]);
        }
        folders.extend([main, owner]);
        match used {
            Use::Project => folders.extend(repository.other_worktrees(git)?.folders),
            Use::Added => others = repository.other_worktrees(git)?.folders,
            Use::DevShell => {}
        }
    }
    folders.extend([root.to_owned(), folder.to_owned()]);
    Ok(Project {
        folders,
        covering,
        others,
    })
}

/// The project that contains a Git folder, for example that of a submodule.
fn owner(git_dir: &Path) -> &Path {
    let inside = git_dir.ancestors().filter(|path| path.ends_with(".git"));
    inside.last().and_then(Path::parent).unwrap_or(git_dir)
}

fn answers(settings: &Settings) -> Answers {
    Answers::new(settings.state.join("projects"))
}

/// Fails if the groups or the answers contradict each other or cannot be read.
pub fn groups(groups: &GroupFolders, settings: &Settings) -> Result<Groups> {
    Groups::new(&groups.folders, answers(settings).read()?, real)
        .with_context(|| format!("cannot use the configuration in {}", groups.file.display()))
}

/// Fails if the profile must not start with these folders. Asks the user if that is not known.
pub fn check(configuration: &Configuration, settings: &Settings, folders: &Folders) -> Result<()> {
    let Some((mut check, projects)) = prepare(configuration, settings, folders)? else {
        return Ok(());
    };
    loop {
        // Nobody has to answer a question if the profile is refused anyway.
        for project in &projects {
            check.refuse(project)?;
        }
        match check.first_unknown(&projects) {
            Some(project) => check.find_out(project)?,
            None => break,
        }
    }
    for reason in check.to_confirm(&projects) {
        check.confirm(&reason)?;
    }
    Ok(())
}

/// What a start with a profile would do, and why.
pub enum Preview {
    Starts,
    Refused(String),
    Asks(String),
}

/// Asks nothing. Only fails if this cannot be found out.
pub fn preview(
    configuration: &Configuration,
    settings: &Settings,
    folders: &Folders,
) -> Result<Preview> {
    let Some((check, projects)) = prepare(configuration, settings, folders)? else {
        return Ok(Preview::Starts);
    };
    for project in &projects {
        if let Err(refused) = check.refuse(project) {
            return Ok(Preview::Refused(refused.to_string()));
        }
    }
    if let Some(project) = check.first_unknown(&projects) {
        let folder = check
            .groups
            .unknown(project)
            .first()
            .map(|f| f.display().to_string());
        return Ok(Preview::Asks(format!(
            "hotdesk asks at the start to which project group {} belongs",
            folder.unwrap_or_default()
        )));
    }
    let to_confirm = check.to_confirm(&projects);
    Ok(match to_confirm.first() {
        Some(Reason { group, folder, .. }) => Preview::Asks(format!(
            "you have to confirm each start, because {} belongs to the project group '{group}'",
            folder.display()
        )),
        None => Preview::Starts,
    })
}

/// Everything that decides whether a profile starts here. Nothing if it starts everywhere.
fn prepare<'a>(
    configuration: &'a Configuration,
    settings: &Settings,
    folders: &Folders,
) -> Result<Option<(Check<'a>, Vec<Project>)>> {
    let Some(profile) = &configuration.profile else {
        return Ok(None);
    };
    let Some(limits) = &profile.limits else {
        return Ok(None);
    };
    let find = |folder: &Path, used| {
        project(folder, &settings.home, &settings.git, used).with_context(|| {
            format!(
                "cannot find out to which project {} belongs",
                folder.display()
            )
        })
    };
    let mut projects = vec![find(&folders.project, Use::Project)?];
    for folder in &folders.added {
        projects.push(find(folder, Use::Added)?);
    }
    if let Choice::Named {
        folder: Some(folder),
        ..
    } = &configuration.dev_shell
    {
        let folder = folder
            .canonicalize()
            .map_err(|error| anyhow!("{error}{}", configuration.dev_shell.hint(&folders.project)))
            .with_context(|| format!("cannot use the dev shell in {}", folder.display()))?;
        projects.push(find(&folder, Use::DevShell)?);
    }
    let check = Check {
        profile: &profile.name,
        limits,
        file: &configuration.groups.file,
        names: configuration.groups.names(),
        groups: groups(&configuration.groups, settings)?,
        answers: answers(settings),
    };
    Ok(Some((check, projects)))
}

struct Check<'a> {
    profile: &'a str,
    limits: &'a Limits,
    /// Contains the groups.
    file: &'a Path,
    names: Vec<&'a str>,
    groups: Groups,
    answers: Answers,
}

impl Check<'_> {
    fn first_unknown<'b>(&self, projects: &'b [Project]) -> Option<&'b Project> {
        let is_unknown = |project: &&Project| !self.groups.unknown(project).is_empty();
        projects.iter().find(is_unknown)
    }

    /// The groups for which the user has to agree each time, each with one reason.
    fn to_confirm(&self, projects: &[Project]) -> Vec<Reason> {
        let mut to_confirm = Vec::<Reason>::new();
        // Only the project itself. An added folder from a group in `ask-in` is accepted without a question. That is
        // fine for work with a public project as a reference, but a private profile should not have a client's group
        // there.
        let project = projects.first();
        for reason in project
            .into_iter()
            .flat_map(|project| self.groups.reasons(project))
        {
            if verdict(self.limits, &reason.group) == Verdict::Ask
                && !to_confirm.iter().any(|other| other.group == reason.group)
            {
                to_confirm.push(reason);
            }
        }
        to_confirm
    }

    /// Fails if a group is known in which the profile does not start.
    fn refuse(&self, project: &Project) -> Result<()> {
        let reasons = self.groups.reasons(project);
        let is_refused = |reason: &&Reason| verdict(self.limits, &reason.group) == Verdict::Refused;
        match reasons.iter().find(is_refused) {
            Some(reason) => bail!("{}", self.refusal(reason)),
            None => Ok(()),
        }
    }

    fn refusal(&self, reason: &Reason) -> String {
        let Reason {
            group,
            folder,
            is_answer,
        } = reason;
        let folder = folder.display();
        let refused = format!(
            "the profile '{}' is not allowed with {folder}",
            self.profile
        );
        if !is_answer {
            return format!(
                "{refused}, which belongs to the project group '{group}'. Only the configuration in {} can change \
                 that",
                self.file.display()
            );
        }
        let mut allowed = self.limits.allowed_in.iter().chain(&self.limits.ask_in);
        let allowed = allowed.next().map_or("GROUP", String::as_str);
        format!(
            "{refused}, because you have answered that it belongs to the project group '{group}'. If that is wrong, \
             'hotdesk projects set {allowed}' in this folder changes it"
        )
    }

    /// Asks once for the group of all folders of a project that have none, and remembers the answer.
    fn find_out(&mut self, project: &Project) -> Result<()> {
        let unknown = self.groups.unknown(project);
        let to_answer = project.without_covered(&unknown);
        // An agent can add worktrees. The user has to see each folder that gets the answer, and no others, because a
        // long list could hide one.
        let question = if let [folder] = to_answer.as_slice() {
            vec![format!(
                "{} is in no project group yet. Which one does it belong to?",
                folder.display()
            )]
        } else {
            let mut lines =
                vec!["these folders of a repository are in no project group yet:".to_owned()];
            lines.extend(
                to_answer
                    .iter()
                    .map(|folder| format!("  {}", folder.display())),
            );
            lines.push("Which one do they belong to?".to_owned());
            lines
        };
        let answer = with_terminal(|terminal| terminal.choose(&question, &self.names));
        let Some(answer) = answer else {
            let shown = to_answer.first().map(|folder| folder.display().to_string());
            let shown = shown.unwrap_or_default();
            bail!(
                "{shown} is in no project group yet, and there is no terminal to ask in. 'hotdesk projects set GROUP' \
                 in this folder adds it to one of these: {}",
                self.names.join(", ")
            );
        };
        let group = answer.with_context(|| {
            format!(
                "the profile '{}' does not start without the project group",
                self.profile
            )
        })?;
        let answers = self.answers.add(&to_answer, group)?;
        for folder in to_answer {
            if let Some(earlier) = answers.get(folder).filter(|earlier| *earlier != group) {
                notice(format!(
                    "{} was added to the project group '{earlier}' in the meantime, and that counts",
                    folder.display()
                ));
            }
        }
        self.groups.update(answers);
        Ok(())
    }

    fn confirm(&self, reason: &Reason) -> Result<()> {
        let belongs = format!(
            "{} belongs to the project group '{}'",
            reason.folder.display(),
            reason.group
        );
        let question = format!("{belongs}. Start {} anyway?", self.profile);
        match with_terminal(|terminal| terminal.confirm(&question)) {
            Some(answer) => ensure!(answer?, "the profile '{}' was not started", self.profile),
            None => bail!(
                "{belongs}, where you have to confirm each start of the profile '{}'. That needs a terminal",
                self.profile
            ),
        }
        Ok(())
    }
}

/// Runs a command that shows or changes the answers. Without one, shows them.
pub fn command(action: Option<&ProjectsAction>, settings: &Settings) -> Result<()> {
    let assigned = GroupFolders::load(&settings.home)?;
    let groups = groups(&assigned, settings)?;
    match action {
        None | Some(ProjectsAction::List) => list(&assigned, &groups),
        Some(ProjectsAction::Set { group, folder }) => {
            let names = assigned.names();
            ensure!(
                !names.is_empty(),
                "there are no project groups in {}",
                assigned.file.display()
            );
            ensure!(
                names.contains(&group.as_str()),
                "there is no project group named '{group}'. Available are: {}",
                names.join(", ")
            );
            let folder = folder_or_current(folder.as_deref())?;
            ensure!(folder.is_dir(), "{} is not a folder", folder.display());
            let project = root(&folder, &settings.home);
            refuse_assigned(&groups, project, &assigned.file)?;
            answers(settings).set(project, group)?;
            notice(format!(
                "{} belongs to the project group '{group}' now",
                project.display()
            ));
            Ok(())
        }
        Some(ProjectsAction::Forget { folder, dry_run }) => {
            let forgetting = Forgetting {
                settings,
                is_dry: *dry_run,
            };
            // Also if it does not exist any more
            let folder = folder_or_current(folder.as_deref())?;
            let project = root(&folder, &settings.home);
            if project != folder && forgetting.lost(&folder)? {
                return Ok(());
            }
            let has_accepted = forgetting.accepted(&folder)?;
            for folder in [&folder, project] {
                if forgetting.group(folder)? {
                    let forgot = forgetting.forgot();
                    notice(format!("{forgot} the answer for {}", folder.display()));
                    return Ok(());
                }
            }
            if has_accepted {
                return Ok(());
            }
            refuse_assigned(&groups, project, &assigned.file)?;
            bail!(
                "there is no answer for {}. 'hotdesk projects' lists those that exist",
                project.display()
            );
        }
    }
}

/// What the user wants to forget, or only wants to see
struct Forgetting<'a> {
    settings: &'a Settings,
    is_dry: bool,
}

impl Forgetting<'_> {
    fn forgot(&self) -> &'static str {
        if self.is_dry {
            "would forget"
        } else {
            "forgot"
        }
    }

    /// The group of a folder. Returns whether there was one.
    fn group(&self, folder: &Path) -> Result<bool> {
        let answers = answers(self.settings);
        if self.is_dry {
            Ok(answers.has(folder))
        } else {
            answers.forget(folder)
        }
    }

    /// Which project files were accepted, for these folders and all others that are wanted. Returns whether there were some.
    fn files(&self, folders: &[&Path], is_wanted: impl Fn(&Path, &Answer) -> bool) -> Result<bool> {
        let accepted = accepted(&self.settings.state);
        let found = if self.is_dry {
            accepted.find(folders, is_wanted)?
        } else {
            accepted.delete(folders, is_wanted)?
        };
        Ok(!found.is_empty())
    }

    /// Everything about a folder that was a project itself when the user gave an answer for it, and is only a part of
    /// another one now. The answers for that one stay. Returns whether it was such a folder.
    fn lost(&self, folder: &Path) -> Result<bool> {
        if !self.files(&[folder], |_, _| false)? {
            return Ok(false);
        }
        self.group(folder)?;
        notice(format!(
            "{} the answers for {}, which is a part of {} now",
            self.forgot(),
            folder.display(),
            root(folder, &self.settings.home).display()
        ));
        Ok(true)
    }

    /// Which project files the user has accepted in any worktree of the repository, also in one that did not seem to
    /// belong to it at that time. Returns whether there were some.
    fn accepted(&self, folder: &Path) -> Result<bool> {
        let home = &self.settings.home;
        let root = root(folder, home);
        // With damaged files of Git, nobody can say which repository it is. The answer of the folder still has to go.
        let repository = identity(folder, home).unwrap_or_else(|_| root.to_owned());
        let is_wanted = |other: &Path, answer: &Answer| {
            // A worktree that is gone does not say any more to which repository it belonged.
            answer.repository.as_deref().map(Path::new) == Some(&repository)
                || is_worktree(other, &repository, home)
        };
        // Those of the folders themselves also if they are damaged
        let has_accepted = self.files(&[folder, root, &repository], is_wanted)?;
        if has_accepted {
            notice(format!(
                "{} which project files you have accepted for {}",
                self.forgot(),
                repository.display()
            ));
        }
        Ok(has_accepted)
    }
}

fn refuse_assigned(groups: &Groups, project: &Path, file: &Path) -> Result<()> {
    if let Some(Reason { group, folder, .. }) = groups.assigned(project) {
        bail!(
            "{} belongs to the project group '{group}', because the configuration in {} assigns {}. Only the \
             configuration can change that",
            project.display(),
            file.display(),
            folder.display()
        );
    }
    Ok(())
}

fn list(assigned: &GroupFolders, groups: &Groups) -> Result<()> {
    if assigned.folders.is_empty() {
        notice(format!(
            "there are no project groups in {}",
            assigned.file.display()
        ));
        return Ok(());
    }
    let is_missing = |reason: &Reason| !reason.is_answer && !reason.folder.is_dir();
    let mut lines: Vec<_> = groups
        .all()
        .map(|reason| {
            let remark = is_missing(&reason).then(|| "missing".to_owned());
            (reason, remark)
        })
        .collect();
    lines.extend(groups.overridden().map(|(answer, reason)| {
        let remark = format!("without effect, the configuration says '{}'", reason.group);
        (answer, Some(remark))
    }));
    lines.sort();
    let width = lines.iter().map(|(reason, _)| reason.group.len()).max();
    let width = width.unwrap_or_default();
    let mut stdout = stdout();
    for (reason, remark) in lines {
        let source = if reason.is_answer {
            "answer"
        } else {
            "configuration"
        };
        let folder = printable(&reason.folder.display().to_string());
        let remark = remark.map_or_else(String::new, |remark| format!("  ({remark})"));
        writeln!(
            stdout,
            "{:width$}  {source:13}  {folder}{remark}",
            reason.group
        )?;
    }
    Ok(())
}

/// What the user has answered for folders that are gone
#[derive(Debug, Default)]
pub struct Leftovers {
    /// The project group for each folder
    pub groups: BTreeMap<PathBuf, String>,
    /// Where project files were accepted
    pub files: Vec<PathBuf>,
}

impl Leftovers {
    /// Those of all folders, or only of a project, which has the path of its main worktree. A worktree that is gone does not
    /// say any more to which project it belonged, except for accepted files.
    pub fn find(settings: &Settings, project: Option<&Path>) -> Result<Self> {
        let is_wanted = |folder: &Path| is_gone(folder) && project.is_none_or(|p| p == folder);
        let mut groups = answers(settings).read()?;
        groups.retain(|folder, _| is_wanted(folder));
        let files = accepted(&settings.state).all()?.into_iter();
        let files = files.filter(|(folder, answer)| {
            let repository = answer.repository.as_deref().map(Path::new);
            is_wanted(folder) || (is_gone(folder) && repository == project)
        });
        Ok(Self {
            groups,
            files: files.map(|(folder, _)| folder).collect(),
        })
    }

    pub fn len(&self) -> usize {
        self.groups.len() + self.files.len()
    }

    pub fn forget(&self, settings: &Settings) -> Result<()> {
        for folder in self.groups.keys() {
            answers(settings).forget(folder)?;
        }
        let files: Vec<_> = self.files.iter().map(PathBuf::as_path).collect();
        accepted(&settings.state).delete(&files, |_, _| false)?;
        Ok(())
    }
}
