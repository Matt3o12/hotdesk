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
    },
}

impl FromStr for Choice {
    type Err = &'static str;

    /// `none`, `NAME`, `FOLDER` or `FOLDER#NAME`. A folder has a slash or is `.`, `..` or `~`.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == "none" {
            return Ok(Self::None);
        }
        let is_folder = |text: &str| text.contains('/') || [".", "..", "~"].contains(&text);
        let (folder, name) = match text.rsplit_once('#') {
            Some((folder, name)) => (folder, name),
            None if is_folder(text) => (text, ""),
            None => ("", text),
        };
        // Nix would understand more, such as a flake on a server or an attribute of another one.
        let is_plain = |c: char| c.is_alphanumeric() || "_-+".contains(c);
        if !name.chars().all(is_plain) {
            return Err("the name of a dev shell only has letters, digits, '-', '_' and '+'");
        }
        if !folder.is_empty() && !is_folder(folder) {
            return Err("before '#', the path of a folder is needed, for example ./shells#name");
        }
        if folder.is_empty() && name.is_empty() {
            return Err("this is empty. Use 'none' to start without a dev shell");
        }
        Ok(Self::Named {
            folder: (!folder.is_empty()).then(|| folder.into()),
            name: (!name.is_empty()).then(|| name.to_owned()),
        })
    }
}

impl Choice {
    /// Makes a relative folder start here, and not where the user is.
    #[must_use]
    pub fn starting_at(self, start: &Path, home: &Path) -> Self {
        match self {
            Self::Named {
                folder: Some(folder),
                name,
            } => Self::Named {
                folder: Some(start.join(expand(&folder, home)).components().collect()),
                name,
            },
            other => other,
        }
    }
}

/// In the form that the user can write, except for the project's shell, which has none.
impl fmt::Display for Choice {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Project => formatter.write_str("that of the project"),
            Self::None => formatter.write_str("none"),
            Self::Named { folder, name } => {
                let folder = folder.as_deref().unwrap_or(Path::new("")).display();
                let name = name.as_deref().unwrap_or_default();
                let folder = folder.to_string();
                // Otherwise, a part of the folder would be taken for a name, or a name for "none".
                let has_mark = !folder.is_empty() && !name.is_empty()
                    || folder.contains('#')
                    || name == "none";
                let mark = if has_mark { "#" } else { "" };
                write!(formatter, "{folder}{mark}{name}")
            }
        }
    }
}

/// The user's shell only does this for options, not for a variable in quotes.
pub fn expand(folder: &Path, home: &Path) -> PathBuf {
    match folder.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => folder.to_owned(),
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
            })
        };
        assert_eq!("none".parse(), Ok(Choice::None));
        assert_eq!("ci".parse(), named(None, Some("ci")));
        assert_eq!("#none".parse(), named(None, Some("none")));
        assert_eq!(".".parse(), named(Some("."), None));
        assert_eq!("./ci".parse(), named(Some("./ci"), None));
        assert_eq!("~/a#b#ci".parse(), named(Some("~/a#b"), Some("ci")));
        for wrong in ["", "#", "a b", "github:a/b#c.d", "shells#ci", "a.b"] {
            assert!(wrong.parse::<Choice>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_choice_can_be_written_and_read_again() {
        for text in [
            "none", "ci", "#none", ".", "./ci", "~/a#b#ci", "/a#b#", "/a#b",
        ] {
            assert_eq!(text.parse::<Choice>().unwrap().to_string(), text);
        }
    }

    #[test]
    fn a_relative_folder_can_start_elsewhere() {
        for (text, expected) in [
            ("./a#ci", "/start/a#ci"),
            ("~/a", "/home/a"),
            ("/a", "/a"),
            ("ci", "ci"),
            ("none", "none"),
        ] {
            let choice = text.parse::<Choice>().unwrap();
            let choice = choice.starting_at(Path::new("/start"), Path::new("/home"));
            assert_eq!(choice.to_string(), expected);
        }
    }

    #[test]
    fn the_home_folder_has_a_short_name() {
        let home = Path::new("/home");
        assert_eq!(expand(Path::new("~/a"), home), Path::new("/home/a"));
        assert_eq!(expand(Path::new("~"), home), Path::new("/home"));
        assert_eq!(expand(Path::new("a/~"), home), Path::new("a/~"));
    }
}
