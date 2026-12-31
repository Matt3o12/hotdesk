//! Whether a VM could change what the next one gets.

use std::{
    path::{Path, PathBuf},
    slice,
};

use anyhow::{Context, Error, Result, ensure};
use hotdesk_config::Setting;
use hotdesk_folders::{Added, Folders};

use super::{Configuration, Files, GROUPS, global::GLOBAL};

impl Configuration {
    /// Fails if a VM could change what the next one gets: the global file, also if it is still missing, or a
    /// link on the way to a mount, a project group or an allowed folder. `state` is a folder that the VM can write to
    /// besides those of the project. Returns the folders whose files can be pasted without a question.
    pub fn check_out_of_reach(
        &self,
        folders: &Folders,
        state: Option<&Path>,
    ) -> Result<Vec<PathBuf>> {
        let (allowed, problems) = self.look_for_reach(folders, &self.added, state);
        match problems.into_iter().next() {
            Some((_, error)) => Err(error),
            None => Ok(allowed),
        }
    }

    /// Everything that [`Configuration::check_out_of_reach`] could fail with, each with its topic. `added` are the folders
    /// besides the project that `folders` has, because this also has to work without those that are wrong.
    pub fn within_reach(
        &self,
        folders: &Folders,
        added: &[Added],
        state: Option<&Path>,
    ) -> Vec<(&'static str, Error)> {
        self.look_for_reach(folders, added, state).1
    }

    /// The only list of these checks. Returns the allowed folders, too, which are only safe if there are no problems.
    fn look_for_reach(
        &self,
        folders: &Folders,
        added: &[Added],
        state: Option<&Path>,
    ) -> (Vec<PathBuf>, Vec<(&'static str, Error)>) {
        let mut problems = Vec::new();
        for folder in added {
            let result = folders.check_added(slice::from_ref(folder), state);
            problems.extend(result.err().map(|error| ("folders", error)));
        }
        let result = self.check_global(folders, state);
        problems.extend(result.err().map(|error| ("configuration", error)));
        if self.limits().is_some() {
            let errors = self.check_groups(folders, state).filter_map(Result::err);
            problems.extend(errors.map(|error| (GROUPS, error)));
        }
        let mut allowed = Vec::new();
        for result in self.allowed(folders, state) {
            match result {
                Ok(folder) => allowed.push(folder),
                Err(error) => problems.push(("pasting", error)),
            }
        }
        (allowed, problems)
    }

    /// The part of this that is about the global file. The user accepts each change of those of the project instead.
    fn check_global(&self, folders: &Folders, state: Option<&Path>) -> Result<()> {
        let Files {
            global, has_global, ..
        } = &self.files;
        let result = folders.check_out_of_reach(global, state);
        result.with_context(|| {
            let file = global.display();
            if *has_global {
                format!("cannot use the configuration in {file}")
            } else {
                format!(
                    "there is no configuration in {file} yet, but an agent could write one. Name another file with \
                     {GLOBAL}, which can be empty"
                )
            }
        })
    }

    /// The folders whose files can be pasted without a question, one result for each. They are free of links, and must not
    /// be resolved again. One that does not exist has no effect.
    fn allowed(
        &self,
        folders: &Folders,
        state: Option<&Path>,
    ) -> impl Iterator<Item = Result<PathBuf>> {
        let Setting { value, source } = &self.config.paste.allow;
        value.iter().map(move |folder| {
            let result = folders.follow_to_name(folder, state);
            result.with_context(|| {
                let folder = folder.display();
                format!("cannot allow to paste files from {folder}, as {source} says")
            })
        })
    }

    /// Like [`Configuration::check_global`] for the folders of the project groups. They only matter if a profile is limited.
    pub fn check_groups(
        &self,
        folders: &Folders,
        state: Option<&Path>,
    ) -> impl Iterator<Item = Result<()>> {
        let all = self.groups.folders.iter().flat_map(|(group, paths)| {
            let group = move |path| (group, path);
            paths.iter().map(group)
        });
        all.map(move |(group, path)| {
            let check = || {
                folders.follow(path, state)?;
                // The name may be wrong, or the folder may have a new one. Its projects would look unknown then.
                ensure!(
                    path.is_dir(),
                    "the folder {} of the project group '{group}' does not exist",
                    path.display()
                );
                Ok(())
            };
            check().with_context(|| {
                format!(
                    "cannot use the project groups in {}",
                    self.groups.file.display()
                )
            })
        })
    }
}
