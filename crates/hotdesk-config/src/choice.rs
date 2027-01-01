use std::{
    fmt,
    path::{Path, PathBuf},
    str::FromStr,
};

use serde::Deserialize;

use crate::query::Query;

/// Which dev shell the user wants.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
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
        /// Which version of the flake, and where in the folder
        query: Query,
        /// The text, if it was read as a folder but could also have been meant as a name
        ambiguous: Option<String>,
    },
    /// From a flake on a server
    Remote {
        /// For Nix
        address: String,
        /// Otherwise the usual one
        name: Option<String>,
    },
}

impl FromStr for Choice {
    type Err = String;

    /// `none`, `NAME`, `#NAME`, `FOLDER` or `FOLDER#NAME`. Without `#`, everything that looks like a folder is one.
    ///
    /// A folder, or nothing before `#`, can have a [`Query`] after `?`. The last `#` and the last `?` count, so another
    /// one after the name of a folder makes everything before it a part of the name.
    ///
    /// The address of a flake on a server has a colon before the first `/`, `?` and `#`. Only Nix understands the rest.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text == "none" {
            return Ok(Self::None);
        }
        if is_address(text) {
            return remote(text);
        }
        let (folder, name) = match text.rsplit_once('#') {
            Some((folder, name)) => (folder, name),
            None if is_folder(text) || text.contains('?') => (text, ""),
            None => ("", text),
        };
        let has_empty_query = folder.ends_with('?');
        let (folder, query) = folder.rsplit_once('?').unwrap_or((folder, ""));
        check_name(name)?;
        if !folder.is_empty() && !is_folder(folder) {
            return Err(
                "before '#' or '?', the path of a folder is needed, for example ./shells#name"
                    .to_owned(),
            );
        }
        // Otherwise, the end of the folder's name would be lost without a word.
        if has_empty_query && !folder.is_empty() && !folder.contains('?') {
            return Err(format!(
                "there is nothing after '?'. If it belongs to the name of the folder, write '{folder}??'"
            ));
        }
        let query = Query::parse(query)?;
        if folder.is_empty() && name.is_empty() && query.is_empty() {
            return Err("this is empty. Use 'none' to start without a dev shell".to_owned());
        }
        Ok(Self::Named {
            folder: (!folder.is_empty()).then(|| folder.into()),
            name: (!name.is_empty()).then(|| name.to_owned()),
            query,
            ambiguous: could_be_name(text).then(|| text.to_owned()),
        })
    }
}

impl TryFrom<String> for Choice {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

/// Without `#`, a folder has a slash or is `.`, `..` or `~`.
fn is_folder(text: &str) -> bool {
    text.contains('/') || [".", "..", "~"].contains(&text)
}

/// Whether this is like `github:` or `git+https:`. A folder with such a name can be written with `./`.
fn is_address(text: &str) -> bool {
    let mut marks = text.matches([':', '/', '?', '#']);
    marks.next() == Some(":")
}

fn remote(text: &str) -> Result<Choice, String> {
    let (address, name) = text.split_once('#').unwrap_or((text, ""));
    let (scheme, rest) = address.split_once(':').unwrap_or_default();
    let is_scheme = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    if !is_scheme || rest.is_empty() || !address.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(
            "this is not the address of a flake, such as github:owner/repo. A folder with a colon in its name starts \
             with './', and the name of a shell with '#'"
                .to_owned(),
        );
    }
    // Nix would look for it in the VM.
    let transport = scheme.rsplit('+').next().unwrap_or_default();
    if ["path", "file"]
        .iter()
        .any(|local| transport.eq_ignore_ascii_case(local))
    {
        return Err(format!(
            "'{scheme}:' is for files on this computer. Write the path of the folder instead, for example ./shells#name"
        ));
    }
    check_name(name)?;
    Ok(Choice::Remote {
        address: address.to_owned(),
        name: (!name.is_empty()).then(|| name.to_owned()),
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
    text.contains('/')
        && !text.contains(['#', '?'])
        && !is_clearly_a_folder
        && check_name(text).is_ok()
}

impl Choice {
    /// Replaces the folder, if the user has named one.
    #[must_use]
    pub fn with_folder(self, change: impl FnOnce(&Path) -> PathBuf) -> Self {
        match self {
            Self::Named {
                folder: Some(folder),
                name,
                query,
                ambiguous,
            } => Self::Named {
                folder: Some(change(&folder)),
                name,
                query,
                ambiguous,
            },
            other => other,
        }
    }

    /// Finds out again whether the user could have meant a name, when only the complete path is left. `start` is where relative
    /// paths begin.
    #[must_use]
    pub fn or_name(mut self, start: &Path) -> Self {
        if let Self::Named {
            folder: Some(folder),
            name: None,
            query,
            ambiguous,
        } = &mut self
            && query.is_empty()
            && let Ok(rest) = folder.strip_prefix(start)
            && let Some(rest) = rest.to_str().filter(|rest| could_be_name(rest))
        {
            *ambiguous = Some(rest.to_owned());
        }
        self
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
            Self::Remote { address, name } => {
                formatter.write_str(address)?;
                name.iter()
                    .try_for_each(|name| write!(formatter, "#{name}"))
            }
            Self::Named {
                folder,
                name,
                query,
                ..
            } => {
                let folder = folder.as_deref().unwrap_or(Path::new("")).display();
                let folder = folder.to_string();
                let name = name.as_deref().unwrap_or_default();
                write!(formatter, "{folder}")?;
                // Otherwise, a part of the folder would be taken for a query.
                if !query.is_empty() || folder.contains('?') {
                    write!(formatter, "?{query}")?;
                }
                // Otherwise, a part of the folder would be taken for a name, or a name for something else.
                let is_alone = folder.is_empty() && query.is_empty();
                let has_mark = !is_alone && !name.is_empty()
                    || folder.contains('#')
                    || name == "none"
                    || name.contains('?')
                    || is_folder(name)
                    || is_address(name);
                let mark = if has_mark { "#" } else { "" };
                write!(formatter, "{mark}{name}")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn folders_and_names_are_told_apart() {
        let named = |folder: Option<&str>, name: Option<&str>| {
            Ok(Choice::Named {
                folder: folder.map(PathBuf::from),
                name: name.map(str::to_owned),
                query: Query::default(),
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
        assert_eq!("./a?b?#c".parse(), named(Some("./a?b"), Some("c")));
        assert_eq!("#a?dir=b".parse(), named(None, Some("a?dir=b")));
        for wrong in ["", "#", "?", "shells#ci", "#a#b", "ci?ref=main", "./a?b"] {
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
    fn a_flake_on_a_server_has_an_address() {
        for (text, address, name) in [
            ("github:a/b", "github:a/b", None),
            ("github:a/b#", "github:a/b", None),
            (
                "github:a/b?ref=v2&dir=x#c.d",
                "github:a/b?ref=v2&dir=x",
                Some("c.d"),
            ),
            (
                "git+https://a.org:80/a.git#b#c",
                "git+https://a.org:80/a.git",
                Some("b#c"),
            ),
            ("flake:nixpkgs#a/b", "flake:nixpkgs", Some("a/b")),
        ] {
            let choice = text.parse::<Choice>().unwrap();
            let expected = Choice::Remote {
                address: address.to_owned(),
                name: name.map(str::to_owned),
            };
            assert_eq!(choice, expected);
            assert_eq!(choice.to_string().parse(), Ok(choice.clone()));
            let moved = choice.clone().with_folder(|_| panic!("this is no folder"));
            assert_eq!(moved.or_name(Path::new("/")), choice);
        }
        for (text, reason) in [
            ("path:/a#b", "files on this computer"),
            ("path:./a", "files on this computer"),
            ("git+file:///a", "files on this computer"),
            ("GIT+FILE:///a", "files on this computer"),
            ("tarball+file:///a", "files on this computer"),
            ("file:///a", "files on this computer"),
            (":a/b", "not the address"),
            ("a b:c", "not the address"),
            ("-a:b", "not the address"),
            ("github:", "not the address"),
            ("github:a b", "not the address"),
            ("github:a/b\n", "not the address"),
            ("github:a/b#\"", "'\"'"),
        ] {
            let error = text.parse::<Choice>().unwrap_err();
            assert!(error.contains(reason), "{text}: {error}");
        }
        for text in ["./a:b", "a/b:c", "#a:b"] {
            let choice = text.parse::<Choice>().unwrap();
            assert!(matches!(choice, Choice::Named { .. }), "{text}");
            assert_eq!(choice.to_string().parse(), Ok(choice), "{text}");
        }
    }

    #[test]
    fn a_mark_at_the_end_of_a_folder_has_to_be_clear() {
        for text in ["./what?", "./what?#ci"] {
            let error = text.parse::<Choice>().unwrap_err();
            assert!(error.contains("write './what??'"), "{text}: {error}");
        }
        for (text, expected) in [
            ("./what??", "./what??"),
            ("./a?dir=.", "./a"),
            ("./a?dir=./#x", "./a#x"),
        ] {
            let choice = text.parse::<Choice>().unwrap();
            assert_eq!(choice.to_string(), expected);
            assert_eq!(expected.parse(), Ok(choice));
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

    /// Every combination of these, also without one of them
    fn queries() -> Vec<Query> {
        const DIRS: &str = "b b/c none a&ref=v1 a#b a?b %23 é";
        const REFERENCES: &str =
            "v1 refs/tags/v1 main none a&dir=b a&rev=b a#ci %23 % é a=b V1 a+b";
        let mut queries = Vec::new();
        for dir in options(DIRS) {
            for reference in options(REFERENCES) {
                for rev in options("0123456789012345678901234567890123456789") {
                    queries.push(Query {
                        dir: dir.as_ref().map(PathBuf::from),
                        reference: reference.clone(),
                        rev,
                    });
                }
            }
        }
        queries
    }

    /// Nothing, and each of the words. `_` stands for a space.
    fn options(words: &str) -> Vec<Option<String>> {
        let words = words.split(' ').map(|word| Some(word.replace('_', " ")));
        [None].into_iter().chain(words).collect()
    }

    /// What the user accepts is compared in this form, so two choices must never have the same one.
    #[test]
    fn different_choices_are_never_written_in_the_same_way() {
        const FOLDERS: &str = "/ /a /a/b /none /a#b /a# /a? /a?b /a?? /a?# /a#? /a?ref=v1 /a?ref=v1#ci /a?dir=b \
                               /a%23b /a%3Fref=v1 /a&ref=v1 /a_b /a_ /a:b /github:a /é /a\nb . ./a ~ ~/a?b#c";
        const NAMES: &str =
            "ci none . .. ~ / a/b ./a /a ~/a a?ref=v1 ? ?? ?ref=v1 a&b %23 % github:a/b -x _ é";
        let mut texts = HashSet::from([Choice::None.to_string()]);
        for folder in options(FOLDERS) {
            for name in options(NAMES) {
                for query in queries() {
                    if folder.is_none() && name.is_none() && query.is_empty() {
                        // Nobody can choose this.
                        continue;
                    }
                    let choice = Choice::Named {
                        folder: folder.as_ref().map(PathBuf::from),
                        name: name.clone(),
                        query,
                        ambiguous: None,
                    };
                    let text = choice.to_string();
                    assert_eq!(text.parse(), Ok(choice), "{text}");
                    assert!(texts.insert(text.clone()), "{text}");
                }
            }
        }
    }

    #[test]
    fn a_complete_path_can_have_a_hint_again() {
        for (text, name) in [
            ("/a/project/repo1", Some("project/repo1")),
            ("/a/ci", None),
            ("/a", None),
            ("/b/project/repo1", None),
            ("/a/project/repo1#ci", None),
            ("/a/project/repo1?ref=main", None),
            ("#project/repo1", None),
        ] {
            let choice = text.parse::<Choice>().unwrap().or_name(Path::new("/a"));
            let expected = name.map_or_else(String::new, |name| {
                format!(". For the project's dev shell with this name, write '.#{name}'")
            });
            assert_eq!(choice.hint(Path::new("/a")), expected, "{text}");
        }
    }

    #[test]
    fn a_choice_can_be_written_and_read_again() {
        for text in [
            "none",
            "ci",
            "#none",
            ".",
            "./ci",
            "~/a#b#ci",
            "/a#b#",
            "/a#b",
            "a/b",
            "#a/b",
            "a.b",
            ".#a/b",
            "#.",
            "#..",
            "#~",
            "#./a",
            "?ref=v1",
            "?ref=v1#a/b",
            ".?ref=v1#ci",
            "./a?ref=v1&dir=b",
            "/a?b?",
            "/a?b?dir=c#d",
            "/a#b?dir=c#",
            "#a?b",
            "/a?b#c?#d",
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
