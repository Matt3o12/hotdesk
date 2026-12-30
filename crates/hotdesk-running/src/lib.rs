//! The running sessions: their names, and what they say about themselves.
//!
//! Where this is stored, and which sessions are still alive, is not known here.

use std::{
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    str::FromStr,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Result, bail};
use hotdesk_notice::printable;
use serde::{Deserialize, Serialize};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// Names become a part of host names, which allow 63.
const MAX_LENGTH: usize = 40;

/// For a folder whose name has nothing that can be used.
const FALLBACK: &str = "project";

/// A name that the user has chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name(String);

impl FromStr for Name {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let is_possible = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        if text.is_empty()
            || text.len() > MAX_LENGTH
            || !text.chars().all(is_possible)
            || text.starts_with('-')
            || text.ends_with('-')
        {
            return Err(format!(
                "a name has up to {MAX_LENGTH} lowercase letters, digits and hyphens, and no hyphen at the start or end"
            ));
        }
        Ok(Self(text.to_owned()))
    }
}

/// What a running session says about itself. Other versions of hotdesk read this too: they ignore fields that they do
/// not know, and a new field has to be optional. Never contains arguments, because they can be secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// Different for each session that there ever was, unlike the name. Empty for older versions.
    #[serde(default)]
    pub id: String,
    pub name: String,
    /// Only to show it. Not every path is valid text.
    pub project: String,
    /// The profile, or the command
    pub runs: String,
    /// The most that its VM can use. Missing for older versions.
    #[serde(default)]
    pub memory_mib: Option<u64>,
    /// In seconds since 1970
    since: u64,
    /// Stands for its kernel and its system. Empty for older versions
    #[serde(default)]
    pub system: String,
    /// The name of the file with its log. Missing if it has none, and for older versions
    #[serde(default)]
    pub log: Option<String>,
}

impl Session {
    /// Nothing if this version does not understand the description.
    pub fn read(description: &[u8]) -> Option<Self> {
        serde_json::from_slice(description).ok()
    }

    /// To sort them, the oldest one first
    pub fn order(&self) -> (u64, &str) {
        (self.since, &self.name)
    }

    /// When it has started. Nothing if that is not a usable time.
    pub fn started(&self) -> Option<SystemTime> {
        UNIX_EPOCH.checked_add(Duration::from_secs(self.since))
    }

    /// For how long it runs. Zero if the clock was set back.
    pub fn age(&self) -> Duration {
        now().saturating_sub(Duration::from_secs(self.since))
    }
}

/// The sessions with these descriptions, the oldest one first. Leaves out what this version does not understand.
pub fn sessions(descriptions: &[Vec<u8>]) -> Vec<Session> {
    let read = descriptions.iter().filter_map(|text| Session::read(text));
    let mut sessions: Vec<_> = read.collect();
    sessions.sort_by(|a, b| a.order().cmp(&b.order()));
    sessions
}

/// An ID for a new session
pub fn new_id() -> io::Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(format!("{:032x}", u128::from_ne_bytes(bytes)))
}

/// What a VM says about itself that only prepares something. No version takes this for a session.
pub const PREPARING: &[u8] = br#"{"preparing":true}"#;

/// A session that is about to start.
#[derive(Debug, Clone)]
pub struct Newcomer {
    /// Without one, the project decides.
    pub name: Option<Name>,
    pub project: PathBuf,
    /// The profile, or the command
    pub runs: String,
    /// Stands for its kernel and its system.
    pub system: String,
    /// Tells the log how the session is called. Returns the name of its file, if there is one.
    pub log: Option<fn(&str) -> Option<String>>,
}

impl Newcomer {
    #[must_use]
    pub fn with_system(self, system: String) -> Self {
        Self { system, ..self }
    }

    /// The description for this session with this ID and this much memory, given those of the others. No other session may
    /// start in the meantime.
    pub fn describe(&self, id: &str, memory_mib: u64, others: &[Vec<u8>]) -> Result<Vec<u8>> {
        let name = self.choose_name(&sessions(others))?;
        let session = Session {
            id: id.to_owned(),
            log: self.log.and_then(|log| log(&name)),
            name,
            project: self.project.to_string_lossy().into_owned(),
            runs: self.runs.clone(),
            memory_mib: Some(memory_mib),
            since: now().as_secs(),
            system: self.system.clone(),
        };
        Ok(serde_json::to_vec(&session)?)
    }

    /// Fails if the user has chosen a name that another session has.
    pub fn choose_name(&self, others: &[Session]) -> Result<String> {
        let user_of = |name: &str| others.iter().find(|other| other.name == name);
        if let Some(Name(name)) = &self.name {
            if let Some(other) = user_of(name) {
                bail!(
                    "the name '{name}' is in use by a session in {}",
                    printable(&other.project)
                );
            }
            return Ok(name.clone());
        }
        let base = from_folder(&self.project);
        let highest = others.iter().filter_map(|other| number(&base, &other.name));
        let Some(highest) = highest.max() else {
            return Ok(base);
        };
        // Numbers of sessions that have ended are not used again, so that the names stay in the order of the starts.
        Ok(numbered(&base, u64::from(highest) + 1))
    }
}

fn numbered(base: &str, number: u64) -> String {
    let end = format!("-{number}");
    shorten(base, MAX_LENGTH - end.len()) + &end
}

/// The number of a session whose name comes from this one. The first has none, and counts as 1.
fn number(base: &str, name: &str) -> Option<u32> {
    if name == base {
        return Some(1);
    }
    let number = name.rsplit_once('-')?.1.parse().ok()?;
    (name == numbered(base, u64::from(number))).then_some(number)
}

fn now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

fn from_folder(folder: &Path) -> String {
    let folder = folder.file_name().unwrap_or_default().to_string_lossy();
    let mut name = String::new();
    // This separates accents from their letters, and only the letters stay.
    for c in folder.nfd().filter(|c| !is_combining_mark(*c)) {
        if c.is_ascii_alphanumeric() {
            name.push(c.to_ascii_lowercase());
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    let name = shorten(&name, MAX_LENGTH);
    if name.is_empty() {
        FALLBACK.to_owned()
    } else {
        name
    }
}

fn shorten(name: &str, length: usize) -> String {
    let start: String = name.chars().take(length).collect();
    start.trim_end_matches('-').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn newcomer(name: Option<&str>, project: &str) -> Newcomer {
        Newcomer {
            name: name.map(|name| name.parse().unwrap()),
            project: project.into(),
            runs: "shell".to_owned(),
            system: "kernel image".to_owned(),
            log: None,
        }
    }

    /// Starts sessions in these folders one after the other, and returns their names.
    fn names(projects: &[&str]) -> Vec<String> {
        let mut descriptions = Vec::new();
        for project in projects {
            let new = newcomer(None, project)
                .describe("id", 2048, &descriptions)
                .unwrap();
            descriptions.push(new);
        }
        let name = |description: &Vec<u8>| Session::read(description).unwrap().name;
        descriptions.iter().map(name).collect()
    }

    #[test]
    fn the_log_gets_the_name_that_is_free() {
        let new = Newcomer {
            log: Some(|name| Some(format!("{name}.log"))),
            ..newcomer(None, "/a")
        };
        let first = new.describe("1", 2048, &[]).unwrap();
        let second = new.describe("2", 2048, &[first]).unwrap();
        let log = Session::read(&second).unwrap().log;
        assert_eq!(log.as_deref(), Some("a-2.log"));
    }

    #[test]
    fn each_id_is_new() {
        let ids = [new_id().unwrap(), new_id().unwrap()];
        assert_ne!(ids[0], ids[1]);
        let description = newcomer(None, "/a").describe(&ids[0], 2048, &[]).unwrap();
        let session = Session::read(&description).unwrap();
        assert_eq!((&session.id, session.memory_mib), (&ids[0], Some(2048)));
        assert_eq!(ids[0].len(), 32);
    }

    #[test]
    fn a_folder_gives_the_name() {
        let long = format!("/{}", "a".repeat(50));
        let hyphen_at_the_end = format!("/{}-b", "a".repeat(39));
        for (folder, expected) in [
            ("/dev/fix-login", "fix-login"),
            ("/dev/My App_2.0", "my-app-2-0"),
            ("/dev/.config", "config"),
            ("/dev/--a  b--", "a-b"),
            ("/dev/Cafe\u{301}", "cafe"),
            ("/dev/Café", "cafe"),
            ("/dev/日本", "project"),
            ("/", "project"),
            (&long, &"a".repeat(40)),
            (&hyphen_at_the_end, &"a".repeat(39)),
        ] {
            assert_eq!(names(&[folder]), [expected], "{folder}");
            assert!(expected.parse::<Name>().is_ok());
        }
    }

    #[test]
    fn a_number_makes_the_name_unique() {
        assert_eq!(
            names(&["/a/main", "/b/main", "/a/main", "/a/main-2"]),
            ["main", "main-2", "main-3", "main-2-2"]
        );
        let long = format!("/{}", "a".repeat(50));
        let second = format!("{}-2", "a".repeat(38));
        assert_eq!(names(&[&long, &long]), ["a".repeat(40), second]);
    }

    #[test]
    fn names_stay_in_the_order_of_the_starts() {
        let next = |running: &[&str], project| {
            let describe = |name: &&str| {
                newcomer(Some(*name), "/b")
                    .describe("id", 2048, &[])
                    .unwrap()
            };
            let others: Vec<_> = running.iter().map(describe).collect();
            newcomer(None, project)
                .choose_name(&sessions(&others))
                .unwrap()
        };
        for (running, expected) in [
            (&[][..], "a"),
            (&["a-2"], "a-3"),
            (&["a", "a-2", "a-4"], "a-5"),
            (&["a-9", "a-10"], "a-11"),
            (&["b", "ab-2", "a-b", "a-2-7", "a-03"], "a"),
            (&["a-4294967295"], "a-4294967296"),
        ] {
            assert_eq!(next(running, "/a"), expected, "{running:?}");
        }
        let long = "a".repeat(50);
        let ninth = format!("{}-9", "a".repeat(38));
        let tenth = format!("{}-10", "a".repeat(37));
        assert_eq!(next(&[&ninth], &format!("/{long}")), tenth);
    }

    #[test]
    fn a_chosen_name_must_be_free() {
        let other = newcomer(Some("api"), "/work/app")
            .describe("id", 2048, &[])
            .unwrap();
        let others = sessions(&[other]);
        let choose = |name, project| newcomer(name, project).choose_name(&others);
        let error = choose(Some("api"), "/b").unwrap_err().to_string();
        assert_eq!(error, "the name 'api' is in use by a session in /work/app");
        assert_eq!(choose(Some("b"), "/work/app").unwrap(), "b");

        // The name of a folder must not look like a message of hotdesk.
        let other = newcomer(Some("api"), "/a\nhotdesk: b").describe("id", 2048, &[]);
        let others = sessions(&[other.unwrap()]);
        let chosen = newcomer(Some("api"), "/b").choose_name(&others);
        let error = chosen.unwrap_err().to_string();
        assert!(error.ends_with("in /a\\nhotdesk: b"), "{error}");
    }

    #[test]
    fn a_folder_with_the_name_of_a_session_gets_a_number() {
        let other = newcomer(Some("api"), "/work/app")
            .describe("id", 2048, &[])
            .unwrap();
        let others = sessions(&[other]);
        let choose = |name, project| newcomer(name, project).choose_name(&others);
        assert_eq!(choose(None, "/api").unwrap(), "api-2");
    }

    #[test]
    fn chosen_names_are_checked() {
        let longest = "a".repeat(40);
        for valid in ["a", "1", "fix-login-2", &longest] {
            assert_eq!(valid.parse(), Ok(Name(valid.to_owned())));
        }
        let too_long = "a".repeat(41);
        for wrong in ["", "-a", "a-", "A", "a b", "a.b", "a_b", "ä", &too_long] {
            assert!(wrong.parse::<Name>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn descriptions_of_other_versions_are_no_error() {
        let later = r#"{"name":"a","project":"/a","runs":"shell","since":5,"later":[1]}"#;
        let session = Session::read(later.as_bytes()).unwrap();
        assert_eq!((session.name.as_str(), session.memory_mib), ("a", None));
        assert_eq!(session.log, None);
        for unknown in [b"" as &[u8], b"{", b"[]", b"{}", PREPARING] {
            assert_eq!(Session::read(unknown), None, "{unknown:?}");
        }
    }

    #[test]
    fn the_oldest_session_comes_first() {
        let session = |name: &str, since| {
            format!(r#"{{"name":"{name}","project":"/a","runs":"shell","since":{since}}}"#)
                .into_bytes()
        };
        let sorted = sessions(&[session("a", 9), session("c", 5), session("b", 5)]);
        let names: Vec<_> = sorted.iter().map(|session| &session.name).collect();
        assert_eq!(names, ["b", "c", "a"]);
        let future = Session::read(&session("a", u64::MAX)).unwrap();
        assert_eq!(future.age(), Duration::ZERO);
        assert_eq!(future.started(), None);
        let started = UNIX_EPOCH + Duration::from_secs(5);
        assert_eq!(sorted[0].started(), Some(started));
    }
}
