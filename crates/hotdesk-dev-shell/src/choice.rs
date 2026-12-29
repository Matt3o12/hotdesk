use std::{
    fmt,
    path::{Path, PathBuf},
    str::FromStr,
};

/// Which dev shell the user wants.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Choice {
    /// That of the project, if it has one
    #[default]
    Project,
    /// Only the plain system
    None,
    Named {
        /// Otherwise the project's flake
        folder: Option<PathBuf>,
        /// Otherwise the usual one
        name: Option<String>,
        /// The text, if it was read as a folder but could also have been meant as a name
        ambiguous: Option<String>,
    },
}

impl FromStr for Choice {
    type Err = &'static str;

    /// `none`, `NAME`, `#NAME`, `FOLDER` or `FOLDER#NAME`. Without `#`, everything that looks like a folder is one.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == "none" {
            return Ok(Self::None);
        }
        let (folder, name) = match text.rsplit_once('#') {
            Some((folder, name)) => (folder, name),
            None if is_folder(text) => (text, ""),
            None => ("", text),
        };
        // Nix would understand more, such as a flake on a server.
        if is_address(folder) {
            return Err(
                "this is the address of a flake, but only a flake in a folder can be used, for example \
                 ./shells#name",
            );
        }
        check_name(name)?;
        if !folder.is_empty() && !is_folder(folder) {
            return Err("before '#', the path of a folder is needed, for example ./shells#name");
        }
        if folder.is_empty() && name.is_empty() {
            return Err("this is empty. Use 'none' to start without a dev shell");
        }
        Ok(Self::Named {
            folder: (!folder.is_empty()).then(|| folder.into()),
            name: (!name.is_empty()).then(|| name.to_owned()),
            ambiguous: could_be_name(text).then(|| text.to_owned()),
        })
    }
}

/// Without `#`, a folder has a slash or is `.`, `..` or `~`.
fn is_folder(text: &str) -> bool {
    text.contains('/') || [".", "..", "~"].contains(&text)
}

/// Whether this starts like `github:` or `git+https:`. A folder with such a name can be written with `./`.
fn is_address(folder: &str) -> bool {
    folder.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    })
}

/// The script in the VM quotes names, so nearly everything is possible.
fn check_name(name: &str) -> Result<(), &'static str> {
    if name.contains('"') {
        // Its paths of attributes have quotes, but nothing to escape one in them. Unlike in its language, '$' has no
        // meaning there.
        return Err("the name of a dev shell cannot have a '\"', because Nix could not find it");
    }
    if name.contains(char::is_control) {
        return Err("the name of a dev shell cannot have control characters, such as a new line");
    }
    Ok(())
}

/// Whether a folder is written in a way that also makes sense as a name.
fn could_be_name(text: &str) -> bool {
    let is_clearly_a_folder = ["/", "./", "../", "~/"]
        .iter()
        .any(|start| text.starts_with(start))
        || text.ends_with('/');
    text.contains('/') && !text.contains('#') && !is_clearly_a_folder && check_name(text).is_ok()
}

impl Choice {
    /// Replaces the folder, if the user has named one.
    #[must_use]
    pub fn with_folder(self, change: impl FnOnce(&Path) -> PathBuf) -> Self {
        match self {
            Self::Named {
                folder: Some(folder),
                name,
                ambiguous,
            } => Self::Named {
                folder: Some(change(&folder)),
                name,
                ambiguous,
            },
            other => other,
        }
    }

    /// The end of a message about a folder that cannot be used. It is empty if only a folder can have been meant.
    #[must_use]
    pub fn hint(&self, project: &Path) -> String {
        match self {
            Self::Named {
                folder: Some(folder),
                ambiguous: Some(text),
                ..
            } => {
                // The usual form in Nix, but the dot is only right where relative paths start in the project.
                let dot = if *folder == project.join(text) {
                    "."
                } else {
                    ""
                };
                format!(". For the project's dev shell with this name, write '{dot}#{text}'")
            }
            _ => String::new(),
        }
    }
}

/// In the form that the user can write, except for the project's shell, which has none.
impl fmt::Display for Choice {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Project => formatter.write_str("that of the project"),
            Self::None => formatter.write_str("none"),
            Self::Named { folder, name, .. } => {
                let folder = folder.as_deref().unwrap_or(Path::new("")).display();
                let name = name.as_deref().unwrap_or_default();
                let folder = folder.to_string();
                // Otherwise, a part of the folder would be taken for a name, or a name for a folder or "none".
                let has_mark = !folder.is_empty() && !name.is_empty()
                    || folder.contains('#')
                    || name == "none"
                    || is_folder(name);
                let mark = if has_mark { "#" } else { "" };
                write!(formatter, "{folder}{mark}{name}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_and_names_are_told_apart() {
        let named = |folder: Option<&str>, name: Option<&str>| {
            Ok(Choice::Named {
                folder: folder.map(PathBuf::from),
                name: name.map(str::to_owned),
                ambiguous: None,
            })
        };
        assert_eq!("none".parse(), Ok(Choice::None));
        assert_eq!("ci".parse(), named(None, Some("ci")));
        assert_eq!("#none".parse(), named(None, Some("none")));
        assert_eq!(".".parse(), named(Some("."), None));
        assert_eq!("./ci".parse(), named(Some("./ci"), None));
        assert_eq!("~/a#b#ci".parse(), named(Some("~/a#b"), Some("ci")));
        assert_eq!("a.b".parse(), named(None, Some("a.b")));
        assert_eq!("#a/b.c".parse(), named(None, Some("a/b.c")));
        assert_eq!(".#a/b".parse(), named(Some("."), Some("a/b")));
        assert_eq!("./a:b/c#d".parse(), named(Some("./a:b/c"), Some("d")));
        for wrong in ["", "#", "shells#ci", "#a#b"] {
            assert!(wrong.parse::<Choice>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_name_can_be_anything_that_nix_finds() {
        for name in [
            ".",
            "..",
            "~",
            "/",
            "-x",
            "--impure",
            "a b",
            " ",
            "é",
            "$(id)",
            "${x}",
            "`id`",
            "';id;'",
            "a\\",
            "a^out",
            "a^*",
            "%22",
            "a?dir=b",
            "a&b",
            "github:a/b",
            "*",
        ] {
            let choice = format!("#{name}").parse::<Choice>().unwrap();
            let Choice::Named {
                folder: None,
                name: Some(found),
                ..
            } = &choice
            else {
                panic!("{choice:?}");
            };
            assert_eq!(found, name);
            assert_eq!(choice.to_string().parse(), Ok(choice), "{name}");
        }
        for (name, reason) in [
            ("a\"b", "'\"'"),
            ("\".x.\"", "'\"'"),
            ("a\nb", "control"),
            ("a\0", "control"),
            ("\u{1b}[2J", "control"),
        ] {
            for start in ["", "#", "./a#"] {
                let error = format!("{start}{name}").parse::<Choice>().unwrap_err();
                assert!(error.contains(reason), "{name:?}: {error}");
            }
        }
    }

    #[test]
    fn a_flake_on_a_server_is_refused() {
        for text in [
            "github:a/b",
            "github:a/b#c",
            "github:a/b#c.d",
            "git+https://example.com/a#b",
            "flake:nixpkgs#a",
            "path:/a#b",
        ] {
            let error = text.parse::<Choice>().unwrap_err();
            assert!(error.contains("address of a flake"), "{text}: {error}");
        }
    }

    #[test]
    fn a_folder_that_could_be_a_name_has_a_hint() {
        for (text, has_hint) in [
            ("project/repo1", true),
            ("./project/repo1", false),
            ("../repo1", false),
            ("~/repo1", false),
            ("/project/repo1", false),
            ("project/", false),
            ("project/repo1#ci", false),
            ("#project/repo1", false),
            ("ci", false),
        ] {
            let choice = text.parse::<Choice>().unwrap();
            let choice = choice.with_folder(|folder| Path::new("/a").join(folder));
            for (project, start) in [("/a", "."), ("/b", "")] {
                let hint = choice.hint(Path::new(project));
                let expected = format!("'{start}#{text}'");
                assert_eq!(hint.contains(&expected), has_hint, "{text}");
                assert_eq!(hint.is_empty(), !has_hint, "{text}");
            }
        }
    }

    #[test]
    fn a_choice_can_be_written_and_read_again() {
        for text in [
            "none", "ci", "#none", ".", "./ci", "~/a#b#ci", "/a#b#", "/a#b", "a/b", "#a/b", "a.b",
            ".#a/b", "#.", "#..", "#~", "#./a",
        ] {
            assert_eq!(text.parse::<Choice>().unwrap().to_string(), text);
        }
    }

    #[test]
    fn only_the_folder_is_replaced() {
        for (text, expected) in [("./a#ci", "/b#ci"), ("ci", "ci"), ("none", "none")] {
            let choice = text.parse::<Choice>().unwrap();
            assert_eq!(choice.with_folder(|_| "/b".into()).to_string(), expected);
        }
    }
}
