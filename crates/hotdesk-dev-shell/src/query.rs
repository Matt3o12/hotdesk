use std::{
    fmt::{self, Write},
    path::{Component, Path, PathBuf},
};

/// What comes after a `?`, with the same meaning as in Nix.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    /// Where the flake is below the folder, if not directly in it
    pub dir: Option<PathBuf>,
    /// A branch, a tag or another reference of Git
    pub reference: Option<String>,
    /// The hash of a commit. It decides if there is a reference too.
    pub rev: Option<String>,
}

impl Query {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut query = Self::default();
        for part in text.split('&').filter(|part| !part.is_empty()) {
            let (name, value) = part.split_once('=').unwrap_or((part, ""));
            let value = decode(value)
                .filter(|value| !value.is_empty() && !value.contains(char::is_control))
                .ok_or_else(|| format!("the parameter '{name}' has no usable value"));
            let is_new = match name {
                "dir" => query.dir.replace(folder(&value?)?).is_none(),
                "ref" => query.reference.replace(reference(value?)?).is_none(),
                "rev" => query.rev.replace(rev(&value?)?).is_none(),
                _ => {
                    return Err(format!(
                        "the parameter '{name}' is not known. After '?', there can be 'ref', 'rev' and 'dir'. \
                         If the '?' belongs to the name of a folder, write another one after the folder"
                    ));
                }
            };
            if !is_new {
                return Err(format!("the parameter '{name}' is there twice"));
            }
        }
        // The folder itself
        query.dir = query.dir.filter(|dir| !dir.as_os_str().is_empty());
        Ok(query)
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Whether the flake comes from a commit, and not from the files of the user.
    pub fn has_commit(&self) -> bool {
        self.reference.is_some() || self.rev.is_some()
    }
}

/// In the form that [`Query::parse`] reads.
impl fmt::Display for Query {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let dir = self.dir.as_deref().and_then(Path::to_str);
        let parts = [
            ("ref", self.reference.as_deref()),
            ("rev", self.rev.as_deref()),
            ("dir", dir),
        ];
        let mut separator = "";
        for (name, value) in parts {
            if let Some(value) = value {
                write!(formatter, "{separator}{name}=")?;
                encode(value, formatter)?;
                separator = "&";
            }
        }
        Ok(())
    }
}

/// A folder that only leads downwards.
fn folder(text: &str) -> Result<PathBuf, String> {
    let mut folder = PathBuf::new();
    for part in Path::new(text).components() {
        match part {
            Component::CurDir => {}
            Component::Normal(name) => folder.push(name),
            _ => return Err("'dir' has to be a folder below the one before '?'".to_owned()),
        }
    }
    Ok(folder)
}

/// Follows the rules of `git check-ref-format` as far as Git would give another meaning to a name.
fn reference(name: String) -> Result<String, String> {
    let is_wrong = name.starts_with(['-', '/'])
        || name.ends_with(['/', '.'])
        || name.contains(|c: char| c == ' ' || "~^:?*[\\".contains(c))
        || ["..", "@{", "//"].iter().any(|part| name.contains(part))
        || name == "@";
    if is_wrong {
        return Err(format!(
            "'{name}' cannot be the name of a branch or a tag. For a commit, there is 'rev'"
        ));
    }
    Ok(name)
}

fn rev(hash: &str) -> Result<String, String> {
    if ![40, 64].contains(&hash.len()) || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!(
            "'rev' needs the full hash of a commit, and not '{hash}'"
        ));
    }
    Ok(hash.to_ascii_lowercase())
}

/// Replaces `%` with two hexadecimal digits.
fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::new();
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(if byte == b'%' {
            let mut digit = || char::from(rest.next()?).to_digit(16);
            u8::try_from(digit()? * 16 + digit()?).ok()?
        } else {
            byte
        });
    }
    String::from_utf8(bytes).ok()
}

fn encode(text: &str, formatter: &mut fmt::Formatter) -> fmt::Result {
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~/".contains(&byte) {
            formatter.write_char(byte.into())?;
        } else {
            write!(formatter, "%{byte:02X}")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn a_query_can_be_written_and_read_again() {
        for (text, expected) in [
            ("ref=main", "ref=main"),
            (
                "dir=a/b&ref=refs/pull/1/head",
                "ref=refs/pull/1/head&dir=a/b",
            ),
            ("ref=%6Dain&", "ref=main"),
            ("dir=./a//b/", "dir=a/b"),
            ("dir=.", ""),
            ("dir=./&ref=main", "ref=main"),
            ("dir=a%20%26%23%3f%25", "dir=a%20%26%23%3F%25"),
            ("ref=%C3%A9", "ref=%C3%A9"),
            ("ref=é", "ref=%C3%A9"),
            ("", ""),
        ] {
            let query = Query::parse(text).unwrap();
            assert_eq!(query.to_string(), expected);
            assert_eq!(Query::parse(expected), Ok(query));
        }
        let query = Query::parse(&format!("rev={HASH}&ref=a")).unwrap();
        assert_eq!(query.rev.as_deref(), Some(HASH));
        assert_eq!(query.reference.as_deref(), Some("a"));
    }

    #[test]
    fn what_nix_or_git_would_read_in_another_way_is_refused() {
        for (text, reason) in [
            ("submodules=1", "'submodules' is not known"),
            ("Ref=a", "'Ref' is not known"),
            ("ref", "'ref' has no usable value"),
            ("ref=", "'ref' has no usable value"),
            ("ref=%", "'ref' has no usable value"),
            ("ref=%+1", "'ref' has no usable value"),
            ("ref=%ff", "'ref' has no usable value"),
            ("ref=a%0Ab", "'ref' has no usable value"),
            ("ref=a&ref=b", "twice"),
            ("ref=--upload-pack", "cannot be the name"),
            ("ref=%2D-all", "cannot be the name"),
            ("ref=main~1", "cannot be the name"),
            ("ref=a..b", "cannot be the name"),
            ("ref=:/text", "cannot be the name"),
            ("ref=main@{1}", "cannot be the name"),
            ("ref=@", "cannot be the name"),
            ("rev=main", "full hash"),
            ("rev=0123456", "full hash"),
            ("rev=--------------------------------------aa", "full hash"),
            ("dir=../a", "'dir' has to be"),
            ("dir=a/../../b", "'dir' has to be"),
            ("dir=/a", "'dir' has to be"),
        ] {
            let error = Query::parse(text).unwrap_err();
            assert!(error.contains(reason), "{text}: {error}");
        }
    }
}
