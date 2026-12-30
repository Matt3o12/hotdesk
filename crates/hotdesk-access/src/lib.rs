//! Says what settings give a VM from outside of it, so that the user can decide about a change.
//!
//! What a session gets from the environment of the host depends on more than one setting. Whoever starts sessions knows that,
//! and says it in [`Session`].
//!
//! Every setting is named here, and nothing stands for "the others". A new one is therefore an error of the compiler until
//! somebody has decided whether it needs a line.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use hotdesk_agent_account::{Address, Influence};
use hotdesk_config::{
    BinaryCache, Cache, Cargo, Choice, Config, Dialogs, Docker, File, Git, Key, Kvm, Mount, Nix,
    Paste, Port, Query, Rosetta, Source, Variable, quote,
};
use hotdesk_notice::is_visible;

/// Something that a session gets, or that hotdesk does not ask about any more.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Access {
    topic: Topic,
    what: What,
    /// How much it is, compared with the same thing in other settings
    level: u64,
    how: String,
    /// The whole value of a variable. It can be a secret, so the line does not show it, but another one is something else.
    value: String,
}

/// What decides about the access of a session
#[derive(Clone, Copy)]
pub struct Session<'a> {
    pub config: &'a Config,
    /// The names of the variables that it gets from the host. Patterns have lines of their own, so this only has to contain
    /// those that have an entry in one of the configurations.
    pub from_host: &'a [String],
    /// What a variable with this name and value can change for the agent of the session
    pub influence: &'a dyn Fn(&str, &str) -> Option<Influence>,
    /// Where the settings of the project come from. The user sees their values in the question, but not those of others.
    pub project: &'a Source,
}

impl Session<'_> {
    /// Whether the session gets a variable with this name, apart from patterns
    fn has(&self, name: &str) -> bool {
        let setting = self.config.env.0.get(name);
        let value = setting.and_then(|setting| setting.value.0.as_ref());
        matches!(value, Some(Variable::Value(_) | Variable::File(_)))
            || self.from_host.iter().any(|other| other == name)
    }

    /// The variables that decide about the server or the login of the agent. An empty one counts as missing.
    fn of_agent(&self) -> impl Iterator<Item = (&str, Influence)> {
        let variables = self.config.env.active();
        let variables = variables.map(|(name, variable, _)| match variable {
            Variable::Value(value) => (name, value.as_str()),
            Variable::File(_) | Variable::Forward => (name, "unknown"),
        });
        let from_host = self.from_host.iter();
        let variables = variables.chain(from_host.map(|name| (name.as_str(), "unknown")));
        let variables = variables.filter(|(name, value)| !value.is_empty() && self.has(name));
        variables.filter_map(|(name, value)| {
            let influence = (self.influence)(name, value)?;
            matches!(influence, Influence::Server | Influence::Login).then_some((name, influence))
        })
    }
}

/// In the order of the lines. What matters most is last, because the question comes right after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Topic {
    Port,
    Extension,
    Git,
    Cache,
    BinaryCache,
    DevShell,
    Dialogs,
    Paste,
    Variable,
    File,
    Mount,
    Agent,
    Pattern,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum What {
    Path(PathBuf),
    /// Chosen by the user
    Name(String),
    /// In the words of hotdesk
    Text(&'static str),
}

/// The difference between two configurations
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Change {
    /// What only the first one gives
    pub gone: Vec<Access>,
    /// What only the second one gives, or more of it
    pub new: Vec<Access>,
}

impl Change {
    /// `project` is the folder of the project, which every session gets.
    pub fn new(before: &Session, after: &Session, project: &Path) -> Self {
        let usual = usual_again(before, after);
        let [before, after] = [before, after].map(|session| all(session, project));
        let missing = |from: &[Access], in_others: &[Access]| {
            let is_covered = |one: &&Access| in_others.iter().any(|other| other.covers(one));
            let missing = from.iter().filter(|one| !is_covered(one));
            missing.cloned().collect()
        };
        let mut new: Vec<_> = missing(&after, &before);
        new.extend(usual);
        new.sort();
        Self {
            gone: missing(&before, &after),
            new,
        }
    }

    /// Adds what is different in sessions with other profiles, given by their names. Each such line names them. What this
    /// change already says is not repeated.
    pub fn add_others(&mut self, others: Vec<(&str, Self)>) {
        let (mut gone, mut new) = (Vec::new(), Vec::new());
        for (profile, other) in others {
            gone.push((profile, other.gone));
            new.push((profile, other.new));
        }
        add_others(&mut self.gone, gone);
        add_others(&mut self.new, new);
    }

    /// Says that nobody can know what sessions with another profile get. That can change without another question.
    pub fn add_unknown(&mut self, profile: &str, problem: &str) {
        let how = format!(
            "is a profile with a mistake, so it is unknown what its sessions get: {problem}"
        );
        let what = What::Name(profile.to_owned());
        self.new.push(access(Topic::Agent, what, 0, how));
        self.new.sort();
    }
}

fn add_others(own: &mut Vec<Access>, others: Vec<(&str, Vec<Access>)>) {
    let mut profiles = BTreeMap::<_, Vec<_>>::new();
    for (profile, all) in others {
        for one in all.into_iter().filter(|one| !own.contains(one)) {
            profiles.entry(one).or_default().push(profile);
        }
    }
    own.extend(profiles.into_iter().map(|(mut one, profiles)| {
        let word = if profiles.len() == 1 {
            "profile"
        } else {
            "profiles"
        };
        one.how = format!(
            "{}, in sessions with the {word} {}",
            one.how,
            profiles.join(" and ")
        );
        one
    }));
    own.sort();
}

impl Access {
    /// Whether somebody who has this gets nothing more with the other one.
    fn covers(&self, other: &Self) -> bool {
        self == other
            || self.topic == other.topic && self.what == other.what && self.level > other.level
    }

    /// On one line. Paths in the home folder start with `~`.
    pub fn show(&self, home: &Path) -> String {
        let what = match &self.what {
            What::Path(path) => match path.strip_prefix(home) {
                Ok(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
                Ok(rest) => plain(&Path::new("~").join(rest).display().to_string()),
                Err(_) => plain(&path.display().to_string()),
            },
            What::Name(name) => plain(name),
            What::Text(text) => (*text).to_owned(),
        };
        format!("{what}  {}", self.how)
    }
}

/// In quotes, if somebody could take a part of it for the words of hotdesk
fn plain(text: &str) -> String {
    let is_plain = |c: char| is_visible(c) && !c.is_whitespace() && c != '"';
    if !text.is_empty() && text.chars().all(is_plain) {
        text.to_owned()
    } else {
        quote(text)
    }
}

/// Everything that this session gets.
fn all(session: &Session, project: &Path) -> Vec<Access> {
    let Session {
        config,
        from_host,
        influence: _,
        project: _,
    } = *session;
    let Config {
        // They decide how much of this computer a VM can use, but not what it sees.
        memory: _,
        cpus: _,
        // Only when the dev shell below is prepared
        dev_shell_refresh: _,
        // Files of a project cannot contain it.
        editor: _,
        dev_shell,
        mounts,
        files,
        env,
        caches,
        ports,
        git,
        kvm,
        rosetta,
        docker,
        cargo,
        nix,
        paste,
        dialogs,
    } = config;
    // Its caches are among the others.
    let Cargo {
        enable: _,
        target: _,
        copy_target: _,
    } = cargo;
    let Nix {
        caches: binary_caches,
    } = nix;
    let mut all: Vec<_> = dev_shell_elsewhere(dev_shell.value.as_deref(), project)
        .into_iter()
        .chain(
            mounts
                .active()
                .filter_map(|(_, mount, _)| of_mount(mount, project)),
        )
        .chain(files.active().map(|(_, file, _)| of_file(file)))
        .chain(
            env.active()
                .filter_map(|(name, one, source)| of_variable(name, one, source, session)),
        )
        .chain(from_host.iter().map(|name| of_host(name)))
        .chain(caches.active().filter_map(|(_, cache, _)| of_cache(cache)))
        .chain(ports.active().map(|(_, port, _)| of_port(*port)))
        .chain(
            binary_caches
                .active()
                .map(|(_, one, _)| of_binary_cache(one)),
        )
        .chain(of_git(git))
        .chain(of_extensions(kvm, rosetta, docker))
        .chain(of_paste(paste))
        .chain([of_dialogs(dialogs)])
        .collect();
    all.sort();
    all.dedup();
    all
}

fn access(topic: Topic, what: What, level: u64, how: impl Into<String>) -> Access {
    Access {
        topic,
        what,
        level,
        how: how.into(),
        value: String::new(),
    }
}

/// That of the project is nothing new for the VM.
fn dev_shell_elsewhere(choice: Option<&str>, project: &Path) -> Option<Access> {
    let (folder, query) = match choice?.parse().ok()? {
        Choice::Named {
            folder: Some(folder),
            name: _,
            query,
            ambiguous: _,
        } => (folder, query),
        Choice::Remote { address, name: _ } => {
            let how = "the dev shell there is downloaded, built and used";
            return Some(access(Topic::DevShell, What::Name(address), 0, how));
        }
        Choice::None | Choice::Project | Choice::Named { folder: None, .. } => return None,
    };
    // Another version can contain what is not in the folder any more. If there is a commit, only that counts.
    let version = match query {
        Query { rev: Some(rev), .. } => format!(", from the commit {rev}"),
        Query {
            reference: Some(name),
            ..
        } => format!(", from the branch or tag {}", plain(&name)),
        // All files of the repository are there in any case, wherever the flake is.
        Query {
            rev: None,
            reference: None,
            dir: _,
        } => String::new(),
    };
    let how = format!("the dev shell there is built and used{version}");
    (!folder.starts_with(project)).then(|| access(Topic::DevShell, What::Path(folder), 0, how))
}

/// Nothing if it is in the project, which the VM can change anyway. A link there cannot lead to something else, because no
/// session starts then.
fn of_mount(Mount { path, read_only }: &Mount, project: &Path) -> Option<Access> {
    let (level, how) = if *read_only {
        (0, "can be read")
    } else {
        (1, "can be read and changed")
    };
    (!path.starts_with(project)).then(|| access(Topic::Mount, What::Path(path.clone()), level, how))
}

/// Where it appears in the VM changes nothing about what the VM learns.
fn of_file(File { source, target: _ }: &File) -> Access {
    let what = What::Path(source.clone());
    access(Topic::File, what, 0, "is copied into the VM")
}

fn of_host(name: &str) -> Access {
    let how = "is passed on with the value on this computer";
    access(Topic::Variable, What::Name(name.to_owned()), 0, how)
}

fn of_variable(
    name: &str,
    variable: &Variable,
    source: &Source,
    session: &Session,
) -> Option<Access> {
    let influence = session.influence;
    let how = match variable {
        Variable::Value(value) => {
            let influence = influence(name, value);
            // The user has just read it in the settings, but may not know what it does.
            if source == session.project {
                return Some(of_agent(name, value, influence?));
            }
            return Some(of_others(name, value, influence, source));
        }
        Variable::File(path) => {
            let mut how = format!("is passed on as the variable {}", plain(name));
            if let Some(influence) = influence(name, "") {
                how = format!("{how}, which {}", effect(influence));
            }
            return Some(access(Topic::File, What::Path(path.clone()), 0, how));
        }
        Variable::Forward if name == "*" => {
            "ALL VARIABLES of this computer are passed on, also those with secrets"
        }
        Variable::Forward if name.contains('*') => {
            "MANY VARIABLES: all of this computer that fit are passed on, also those with secrets"
        }
        // It is in `Session::from_host`.
        Variable::Forward => return None,
    };
    Some(access(Topic::Pattern, What::Name(name.to_owned()), 0, how))
}

/// A variable with which somebody could lead conversations to a server or an account of his own
fn of_agent(name: &str, value: &str, influence: Influence) -> Access {
    let (what, how) = match influence {
        Influence::Server | Influence::Endpoint if !value.is_empty() => {
            // The rest of a URL can hide the server, or contain a login.
            let server = Address::from_url(value).map(|address| address.to_string());
            let how = format!(
                "can get the agent's conversations and login, because of {}",
                plain(name)
            );
            (server.unwrap_or_else(|| value.to_owned()), how)
        }
        _ => (name.to_owned(), effect(influence).to_owned()),
    };
    Access {
        value: value.to_owned(),
        ..access(Topic::Agent, What::Name(what), 0, how)
    }
}

/// A value that is not in the question, because the project does not set it. It can be a secret, so only the server in it is
/// shown.
fn of_others(name: &str, value: &str, influence: Option<Influence>, source: &Source) -> Access {
    let origin = match source {
        Source::Profile { name, .. } => format!("the profile {}", plain(name)),
        _ => "your global configuration".to_owned(),
    };
    let is_server = matches!(influence, Some(Influence::Server | Influence::Endpoint));
    match influence {
        Some(influence) if !is_server || Address::from_url(value).is_some() => {
            let mut access = of_agent(name, value, influence);
            access.how = format!("{}, with the value in {origin}", access.how);
            access
        }
        _ => {
            let how = format!("is passed on with the value in {origin}");
            Access {
                value: value.to_owned(),
                ..access(Topic::Variable, What::Name(name.to_owned()), 0, how)
            }
        }
    }
}

/// Without a variable, the agent goes back to what it uses otherwise. That is neither more nor less, but the conversations go
/// somewhere else.
fn usual_again(before: &Session, after: &Session) -> Vec<Access> {
    let gone = before.of_agent().filter(|(name, _)| !after.has(name));
    let gone =
        gone.filter(|(_, influence)| !after.of_agent().any(|(_, other)| other == *influence));
    let lines = gone.map(|(name, influence)| {
        let what = match influence {
            Influence::Login => "login",
            _ => "server",
        };
        let name = plain(name);
        let how = format!("can use its usual {what} again, because {name} is gone");
        access(Topic::Agent, What::Text("the agent"), 0, how)
    });
    let mut lines: Vec<_> = lines.collect();
    lines.sort();
    lines.dedup();
    lines
}

fn effect(influence: Influence) -> &'static str {
    match influence {
        Influence::Server | Influence::Endpoint => {
            "can decide which server gets the agent's conversations and login"
        }
        Influence::Login => "can decide which account or provider gets the agent's conversations",
        Influence::Trust => "can decide which servers the agent trusts",
    }
}

fn of_cache(cache: &Cache) -> Option<Access> {
    let Cache {
        path,
        kind: _,
        key,
        is_copied: _,
    } = cache;
    let others = match key {
        // Only this project gets it.
        Key::Repo | Key::Worktree => return None,
        Key::Profile => "all projects with this profile".to_owned(),
        Key::Global | Key::Own(_) => format!("all projects with the key '{key}'"),
    };
    let how = format!("is a cache that {others} share");
    Some(access(Topic::Cache, What::Name(path.clone()), 0, how))
}

fn of_port(Port { port }: Port) -> Access {
    let how = "is a port of the VM that this computer can use";
    access(Topic::Port, What::Name(port.to_string()), 0, how)
}

fn of_binary_cache(BinaryCache { url, public_keys }: &BinaryCache) -> Access {
    let how = format!(
        "is trusted by Nix in the VM for programs signed with {}",
        public_keys.join(", ")
    );
    access(Topic::BinaryCache, What::Name(url.clone()), 0, how)
}

fn of_git(git: &Git) -> impl Iterator<Item = Access> {
    let Git {
        copy_ignore,
        other_worktrees,
    } = git;
    let ignore = copy_ignore.value.then(|| {
        let what = What::Text("your global ignore file for Git");
        access(Topic::Git, what, 0, "is copied into the VM")
    });
    let worktrees = other_worktrees.value.then(|| {
        let what = What::Text("the other worktrees of the project");
        access(Topic::Git, what, 0, "can be read")
    });
    ignore.into_iter().chain(worktrees)
}

/// Whether a session starts without them does not matter here.
fn of_extensions(
    Kvm { enable, require: _ }: &Kvm,
    rosetta: &Rosetta,
    Docker { enable: docker }: &Docker,
) -> impl Iterator<Item = Access> {
    let Rosetta {
        enable: rosetta,
        require: _,
    } = rosetta;
    let all = [
        (
            enable.value,
            "KVM",
            "lets programs in the VM run VMs on this computer",
        ),
        (
            rosetta.value,
            "Rosetta",
            "of this computer runs programs for Intel and AMD processors in the VM",
        ),
        (
            docker.value,
            "Docker",
            "can be used in the VM, and its images are kept for the project",
        ),
    ];
    let enabled = all.into_iter().filter(|(is_enabled, ..)| *is_enabled);
    enabled.map(|(_, name, how)| access(Topic::Extension, What::Text(name), 0, how))
}

fn of_paste(Paste { enable, allow }: &Paste) -> impl Iterator<Item = Access> {
    let enabled = enable.value.then(|| {
        let what = What::Text("images and files");
        access(Topic::Paste, what, 0, "can be pasted with Ctrl+V")
    });
    let how = "files in it can be pasted without a question";
    let folders = allow.value.iter().cloned();
    let folders = folders.map(move |folder| access(Topic::Paste, What::Path(folder), 0, how));
    enabled.into_iter().chain(folders)
}

/// The shorter, the easier it is to agree by accident.
fn of_dialogs(Dialogs { delay }: &Dialogs) -> Access {
    let delay = delay.value;
    let time = u64::try_from(delay.duration().as_micros()).unwrap_or(u64::MAX);
    let how = format!("accept an answer after only {delay} seconds");
    access(Topic::Dialogs, What::Text("dialogs"), u64::MAX - time, how)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_config::Layer;

    fn config(content: &str) -> Config {
        let mut config = Config::default();
        config.apply(Layer::parse(content).unwrap(), &Source::Default);
        config
    }

    /// What is gone and what is new
    fn change(before: &str, after: &str) -> [Vec<String>; 2] {
        let project = Path::new("/home/me/shop");
        let [before, after] = [before, after].map(config);
        // Only what has an entry of its own, like without patterns
        let from_host = |config: &Config| -> Vec<_> {
            let forwarded = config.env.active();
            let forwarded = forwarded
                .filter(|(name, one, _)| matches!(one, Variable::Forward) && !name.contains('*'));
            forwarded.map(|(name, ..)| name.to_owned()).collect()
        };
        let influence = |name: &str, _: &str| match name {
            "SERVER" => Some(Influence::Server),
            "KEY" => Some(Influence::Login),
            "CERT" => Some(Influence::Trust),
            _ => None,
        };
        let session = |config, from_host| Session {
            config,
            from_host,
            influence: &influence,
            project: &Source::Default,
        };
        let Change { gone, new } = Change::new(
            &session(&before, &from_host(&before)),
            &session(&after, &from_host(&after)),
            project,
        );
        [gone, new].map(|all| {
            let all = all.iter().map(|one| one.show(Path::new("/home/me")));
            all.collect()
        })
    }

    #[test]
    fn everything_from_outside_has_a_line() {
        let content = r#"
            memory = "8G"
            cpus = 1
            dev-shell = "/home/me/shells#ci"
            [mounts]
            notes = "/home/me/notes"
            data = { path = "/data", read-only = true }
            off = false
            [files]
            npm = { source = "/home/me/.npmrc", target = "~/.other" }
            [env]
            PLAIN = "a"
            SERVER = "https://good.example@bad.example/a"
            TOKEN = { file = "/token" }
            EDITOR = { forward = true }
            "AWS_*" = { forward = true }
            [caches]
            build = "build"
            tree = { path = "tree", key = ":worktree" }
            tool = { path = "~/.tool", key = ":global" }
            own = { path = "~/.own", key = "work" }
            [ports]
            web = 3000
            [kvm]
            enable = true
            [rosetta]
            enable = true
            [docker]
            enable = true
            [cargo]
            enable = true
            [nix.caches.team]
            url = "https://a.example"
            public-keys = ["main:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="]
            [paste]
            allow = ["/home/me"]
            [dialogs]
            delay = 0.2
        "#;
        let [gone, new] = change("", content);
        assert_eq!(gone, [""; 0]);
        assert_eq!(
            new,
            [
                "3000  is a port of the VM that this computer can use",
                "Docker  can be used in the VM, and its images are kept for the project",
                "KVM  lets programs in the VM run VMs on this computer",
                "Rosetta  of this computer runs programs for Intel and AMD processors in the VM",
                "~/.own  is a cache that all projects with the key 'work' share",
                "~/.tool  is a cache that all projects with the key ':global' share",
                "https://a.example  is trusted by Nix in the VM for programs signed with main:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
                "~/shells  the dev shell there is built and used",
                "dialogs  accept an answer after only 0.2 seconds",
                "~  files in it can be pasted without a question",
                "EDITOR  is passed on with the value on this computer",
                "~/.npmrc  is copied into the VM",
                "/token  is passed on as the variable TOKEN",
                "/data  can be read",
                "~/notes  can be read and changed",
                "bad.example:443  can get the agent's conversations and login, because of SERVER",
                "AWS_*  MANY VARIABLES: all of this computer that fit are passed on, also those with secrets",
            ]
        );
        let [gone, back] = change(content, "");
        assert_eq!(gone, new);
        assert_eq!(
            back,
            ["the agent  can use its usual server again, because SERVER is gone"]
        );
        assert_eq!(change(content, content), [[""; 0], [""; 0]]);
    }

    #[test]
    fn a_missing_line_can_mean_more() {
        let off = "[git]\nother-worktrees = false\ncopy-ignore = false\n[paste]\nenable = false";
        let [gone, new] = change(off, "");
        assert_eq!(gone, [""; 0]);
        assert_eq!(
            new,
            [
                "the other worktrees of the project  can be read",
                "your global ignore file for Git  is copied into the VM",
                "images and files  can be pasted with Ctrl+V"
            ]
        );
    }

    #[test]
    fn less_of_the_same_is_not_new() {
        let mount =
            |read_only| format!("[mounts]\na = {{ path = \"/a\", read-only = {read_only} }}");
        let [gone, new] = change(&mount(true), &mount(false));
        assert_eq!(
            (gone.len(), new),
            (0, vec!["/a  can be read and changed".to_owned()])
        );
        let [gone, new] = change(&mount(false), &mount(true));
        assert_eq!((gone.len(), new.len()), (1, 0));

        let delay = |seconds| format!("[dialogs]\ndelay = {seconds}");
        for (before, after, is_new) in [
            ("0.3", "0.2", true),
            ("0.2", "0.3", false),
            ("2.0", "0.5", true),
            ("2.0", "1.0", true),
            ("0.5", "2.0", false),
        ] {
            let [_, new] = change(&delay(before), &delay(after));
            assert_eq!(!new.is_empty(), is_new, "{before} {after}");
        }
        // The same folder under another name, or a second time
        assert_eq!(
            change(&mount(false), "[mounts]\nb = \"/a\"\nc = \"/a\""),
            [[""; 0], [""; 0]]
        );
    }

    #[test]
    fn variables_that_lead_conversations_somewhere_else_stand_out() {
        let new = |before: &str, after: &str| {
            let [_, new] = change(&format!("[env]\n{before}"), &format!("[env]\n{after}"));
            new
        };
        assert_eq!(
            new(
                "",
                "KEY = \"secret\"\nCERT = { file = \"/cert\" }\nSERVER = \"my resource\""
            ),
            [
                "/cert  is passed on as the variable CERT, which can decide which servers the agent trusts",
                "KEY  can decide which account or provider gets the agent's conversations",
                "\"my resource\"  can get the agent's conversations and login, because of SERVER",
            ]
        );
        assert_eq!(
            new("", "SERVER = \"\""),
            ["SERVER  can decide which server gets the agent's conversations and login"]
        );
        // The lines are the same, but what they stand for is not.
        for (before, after) in [
            ("KEY = \"a\"", "KEY = \"b\""),
            (
                "SERVER = \"https://a.example/1\"",
                "SERVER = \"https://a.example/2\"",
            ),
        ] {
            assert_eq!(new(before, after).len(), 1, "{after}");
            assert_eq!(new(after, after), [""; 0]);
        }
    }

    #[test]
    fn without_its_variable_the_agent_goes_back_to_what_is_usual() {
        let again = |what, name| {
            format!("the agent  can use its usual {what} again, because {name} is gone")
        };
        for (before, after, expected) in [
            (
                "SERVER = \"https://a.example\"",
                "",
                again("server", "SERVER"),
            ),
            ("KEY = \"a\"", "KEY = false", again("login", "KEY")),
            ("KEY = { file = \"/a\" }", "", again("login", "KEY")),
            ("CERT = \"a\"", "", String::new()),
            ("OTHER = \"a\"", "", String::new()),
            ("SERVER = \"\"", "", String::new()),
        ] {
            let [_, new] = change(&format!("[env]\n{before}"), &format!("[env]\n{after}"));
            assert_eq!(new.join("\n"), expected, "{before}");
        }
        // Something else takes its place.
        let [_, new] = change(
            "[env]\nSERVER = \"https://a.example\"",
            "[env]\nSERVER = \"b\"",
        );
        assert_eq!(new.len(), 1);
        assert!(new[0].starts_with("b  can get"), "{new:?}");
    }

    #[test]
    fn a_folder_in_the_project_is_nothing_new() {
        let mount = |path| change("", &format!("[mounts]\na = \"{path}\""))[1].len();
        for (path, count) in [
            ("/home/me/shop", 0),
            ("/home/me/shop/notes", 0),
            ("/home/me/shopping", 1),
            ("/home/me", 1),
        ] {
            assert_eq!(mount(path), count, "{path}");
        }
    }

    #[test]
    fn sessions_with_other_profiles_are_named() {
        let of = |name: &str| access(Topic::Variable, What::Name(name.to_owned()), 0, "is there");
        let change = |gone: &[&str], new: &[&str]| {
            let [gone, new] = [gone, new].map(|all| all.iter().map(|name| of(name)).collect());
            Change { gone, new }
        };
        let mut own = change(&["A"], &["B"]);
        own.add_others(vec![
            ("one", change(&["A", "B"], &["A", "B", "C"])),
            ("two", change(&[], &["C"])),
        ]);
        let show = |all: &[Access]| {
            let all = all.iter().map(|one| one.show(Path::new("/home/me")));
            all.collect::<Vec<_>>()
        };
        assert_eq!(
            show(&own.gone),
            [
                "A  is there",
                "B  is there, in sessions with the profile one"
            ]
        );
        assert_eq!(
            show(&own.new),
            [
                "A  is there, in sessions with the profile one",
                "B  is there",
                "C  is there, in sessions with the profiles one and two",
            ]
        );
    }

    #[test]
    fn a_dev_shell_in_the_project_is_nothing_new() {
        for shell in ["none", "ci", "/home/me/shop/shells#ci"] {
            let content = format!("dev-shell = \"{shell}\"");
            assert_eq!(change("", &content), [[""; 0], [""; 0]], "{shell}");
        }
    }

    #[test]
    fn a_dev_shell_from_a_server_is_new() {
        let shell = |choice: &str| format!("dev-shell = \"{choice}\"");
        let line = |address: &str| {
            let line = format!("{address}  the dev shell there is downloaded, built and used");
            vec![line]
        };
        let (one, other) = ("github:a/b", "github:a/b?ref=v1");
        assert_eq!(change("", &shell(one)), [vec![], line(one)]);
        assert_eq!(change(&shell(one), &shell(other)), [line(one), line(other)]);
        let same = change(&shell(one), &shell("github:a/b#ci"));
        assert_eq!(same, [[""; 0], [""; 0]]);
    }

    #[test]
    fn another_version_of_a_dev_shell_elsewhere_is_new() {
        const REV: &str = "0123456789012345678901234567890123456789";
        let shell = |choice: &str| format!("dev-shell = \"/home/me/{choice}\"");
        let line =
            |version: &str| format!("~/shells  the dev shell there is built and used{version}");
        let by_rev = format!("shells?rev={REV}");
        let with_both = format!("shells?ref=v1&rev={REV}");
        let versions = [
            ("shells", ""),
            ("shells?ref=v1", ", from the branch or tag v1"),
            (
                "shells?ref=a%C2%A0b",
                ", from the branch or tag \"a\\U000000A0b\"",
            ),
            (&by_rev, &format!(", from the commit {REV}")),
        ];
        for (before, old) in versions {
            for (after, new) in versions {
                let expected = if before == after {
                    [vec![], vec![]]
                } else {
                    [vec![line(old)], vec![line(new)]]
                };
                assert_eq!(change(&shell(before), &shell(after)), expected);
            }
        }
        for (before, after) in [
            ("shells#a", "shells#b/c"),
            ("shells?dir=a", "shells"),
            ("shells?ref=v1#a", "shells?ref=v1&dir=a"),
            (&by_rev, &with_both),
            // The VM gets the project with its Git data anyway.
            ("shop", "shop?ref=v1"),
        ] {
            let none = [[""; 0], [""; 0]];
            assert_eq!(change(&shell(before), &shell(after)), none, "{after}");
        }
    }

    #[test]
    fn names_cannot_pass_for_the_words_of_hotdesk() {
        let content = "[mounts]\na = \"/a  can be read\"\nb = \"/b\\n\\u202e\"\n\
                       [env]\n\"*\" = { forward = true }";
        assert_eq!(
            change("", content)[1],
            [
                "\"/a  can be read\"  can be read and changed",
                "\"/b\\n\\U0000202E\"  can be read and changed",
                "*  ALL VARIABLES of this computer are passed on, also those with secrets",
            ]
        );
    }
}
