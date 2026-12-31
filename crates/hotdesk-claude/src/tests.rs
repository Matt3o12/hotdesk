use super::*;
use std::os::unix::fs::symlink;
use tempfile::TempDir;

/// A home folder with a project, a secret, and a state folder.
struct Fixture {
    _folder: TempDir,
    home: PathBuf,
    is_trusted: bool,
}

impl Fixture {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(folder.path()).unwrap();
        for path in [".claude/skills", "project", "secrets"] {
            fs::create_dir_all(home.join(path)).unwrap();
        }
        fs::write(home.join("secrets/key"), "top-secret").unwrap();
        Self {
            _folder: folder,
            home,
            is_trusted: false,
        }
    }

    fn write(&self, path: &str, content: &str) {
        fs::write(self.home.join(path), content).unwrap();
    }

    fn section(&self, is_named: bool) -> Section {
        self.section_with(is_named, &[])
    }

    fn section_with(&self, is_named: bool, environment: &[(&str, &str)]) -> Section {
        self.section_naming(is_named, environment, &[])
    }

    fn section_naming(
        &self,
        is_named: bool,
        environment: &[(&str, &str)],
        named: &[String],
    ) -> Section {
        self.section_of(is_named, environment, named, Kept::WithUser, None)
    }

    fn section_kept(&self, kept: Kept, instructions: Option<&str>) -> Section {
        self.section_of(false, &[], &[], kept, instructions)
    }

    fn section_of(
        &self,
        is_named: bool,
        environment: &[(&str, &str)],
        named: &[String],
        kept: Kept,
        instructions: Option<&str>,
    ) -> Section {
        let folder = self.home.join(".claude");
        let project = self.home.join("project");
        let programs = Programs::new("/usr/bin/bash\n/usr/bin/cat\n/usr/bin/sh\n");
        let host = Host {
            home: &self.home,
            project: &project,
            state: &folder,
            kept,
            instructions,
            visible: &[project.clone(), folder.clone()]
                [..if kept == Kept::WithUser { 2 } else { 1 }],
            caches: &[],
            programs: &programs,
        };
        let state = State {
            folder: folder.clone(),
            is_named,
        };
        let environment = environment.iter();
        let environment = environment.map(|(name, value)| (name.into(), value.into()));
        let trust = Trust {
            repository: &project,
            is_known: self.is_trusted,
        };
        rules(&state, &host, &trust, environment, named).unwrap()
    }
}

impl Section {
    fn content(&self, target: &Path) -> Option<&[u8]> {
        self.rules.iter().find_map(|rule| match rule {
            Rule::File(file) | Rule::Cover(file) if file.target == target => {
                Some(file.content.as_slice())
            }
            _ => None,
        })
    }

    fn mount(&self) -> Option<&Mount> {
        self.rules.iter().find_map(|rule| match rule {
            Rule::Mount(mount) => Some(mount),
            _ => None,
        })
    }

    fn has_warning(&self, text: &str) -> bool {
        let warnings = self.warnings.iter().chain(&self.uncertain_warnings);
        warnings.into_iter().any(|warning| warning.contains(text))
    }
}

#[test]
fn the_place_of_the_state_depends_on_the_variable() {
    let fixture = Fixture::new();
    fixture.write(".claude.json", "{\"a\": 1}");
    fixture.write(".claude/settings.json", "{\"apiKeyHelper\": \"missing\"}");
    let source = fixture.home.join(".claude");
    let usual = Path::new("/home/agent/.claude");
    let copy = Path::new("/home/agent/.claude.json");

    let section = fixture.section(false);
    assert_eq!(section.mount().unwrap().target, usual);
    assert_eq!(section.content(copy).unwrap(), b"{\"a\": 1}");
    assert_eq!(section.content(&usual.join(SETTINGS)).unwrap(), b"{}");
    assert!(section.has_warning("left out: apiKeyHelper"));

    let section = fixture.section(true);
    assert_eq!(section.mount().unwrap().target, source);
    assert_eq!(section.content(copy), None);
    assert_eq!(section.content(&source.join(SETTINGS)).unwrap(), b"{}");
    let variable = Rule::Variable(VARIABLE.to_owned(), source.into());
    assert!(section.rules.contains(&variable));
}

#[test]
fn a_state_for_vms_gets_copies_of_what_the_user_has_written() {
    let fixture = Fixture::new();
    fixture.write(
        ".claude.json",
        r#"{"theme": "light", "primaryApiKey": "sk-secret"}"#,
    );
    fixture.write(
        ".claude/.credentials.json",
        r#"{"claudeAiOauth": "secret"}"#,
    );
    fixture.write(".claude/history.jsonl", "secret");
    fixture.write(".claude/CLAUDE.md", "found by others");
    fixture.write(".claude/skills/own.md", "a skill");
    fixture.write(".claude/status.sh", "#!/bin/sh");
    fixture.write(
        ".claude/settings.json",
        r#"{"apiKeyHelper": "echo secret", "fileSuggestion": {"type": "command", "command": "missing"},
            "env": {"ANTHROPIC_AUTH_TOKEN": "secret", "MAX_THINKING_TOKENS": "5"},
            "statusLine": {"type": "command", "command": "~/.claude/status.sh"}}"#,
    );
    let place = Path::new("/home/agent/.claude");
    let staged = Path::new("/home/agent/.hotdesk/from-host");
    let state = fixture.home.join("states/a");
    for (kept, folder) in [(Kept::ForVms(&state), staged), (Kept::Lost, place)] {
        let section = fixture.section_kept(kept, Some("be brief"));
        for rule in &section.rules {
            if let Rule::File(file) | Rule::Cover(file) = rule {
                let content = String::from_utf8_lossy(&file.content);
                assert!(!content.contains("secret"), "{file:?}");
                assert!(!content.contains("found by others"), "{file:?}");
            }
        }
        assert_eq!(
            section.content(&folder.join("skills/own.md")).unwrap(),
            b"a skill"
        );
        assert_eq!(
            section.content(&folder.join("status.sh")).unwrap(),
            b"#!/bin/sh"
        );
        let settings = section.content(&folder.join(SETTINGS)).unwrap();
        let settings: Value = serde_json::from_slice(settings).unwrap();
        // The VM has the script, but not the other command.
        assert_eq!(settings["statusLine"]["command"], "~/.claude/status.sh");
        assert_eq!(settings.get("apiKeyHelper"), None);
        assert_eq!(settings["env"], json!({ "MAX_THINKING_TOKENS": "5" }));
        assert!(section.has_warning("left out: fileSuggestion"));
        assert!(section.has_warning("a login: apiKeyHelper, env.ANTHROPIC_AUTH_TOKEN"));
        let managed = section.content(Path::new(MANAGED_MEMORY)).unwrap();
        assert!(managed.ends_with(b"be brief\n"));
        assert!(section.trust_question.is_none());
        assert!(
            section
                .rules
                .contains(&Rule::Variable(VARIABLE.to_owned(), place.into()))
        );
        let mount = section
            .mount()
            .map(|mount| (&*mount.source, &*mount.target));
        assert_eq!(mount, (kept != Kept::Lost).then_some((&*state, place)));
        let first = section.content(&place.join(OWN_FILE));
        let expected = (kept == Kept::Lost).then_some(br#"{"theme":"light"}"# as &[u8]);
        assert_eq!(first, expected);
        hotdesk_rules::Plan::new(section.rules).unwrap();
    }
}

#[test]
fn other_instructions_replace_those_of_the_state() {
    let fixture = Fixture::new();
    // Does not work in the VM, but nobody misses it.
    symlink("/missing", fixture.home.join(".claude/CLAUDE.md")).unwrap();
    for instructions in ["for the VM", ""] {
        let section = fixture.section_kept(Kept::WithUser, Some(instructions));
        let managed = section.content(Path::new(MANAGED_MEMORY)).unwrap();
        let text = String::from_utf8_lossy(managed);
        assert_eq!(text.contains("for the VM"), !instructions.is_empty());
        assert!(section.rules.iter().any(|rule| matches!(
            rule,
            Rule::Script(script) if script.contains(" '/home/agent/.claude/CLAUDE.md'")
        )));
        assert_eq!(section.warnings, [""; 0]);
    }
}

#[test]
fn a_state_for_vms_works_without_anything_on_the_host() {
    let fixture = Fixture::new();
    fs::remove_dir_all(fixture.home.join(".claude")).unwrap();
    let state = fixture.home.join("states/a");
    let section = fixture.section_kept(Kept::ForVms(&state), None);
    let staged = Path::new("/home/agent/.hotdesk/from-host");
    assert_eq!(section.content(&staged.join(SETTINGS)).unwrap(), b"{}");
    assert_eq!(section.warnings, [""; 0]);
    // What an agent has left there has no effect.
    let script = section.rules.iter().find_map(|rule| match rule {
        Rule::Script(script) => Some(script),
        _ => None,
    });
    for tree in TREES {
        assert!(script.unwrap().contains(&format!("/.claude/{tree}'\n")));
    }
}

#[test]
fn links_do_not_lead_to_other_files() {
    let fixture = Fixture::new();
    let state = fixture.home.join(".claude");
    let secret = fixture.home.join("secrets/key");
    for link in [
        state.join("CLAUDE.md"),
        state.join("skills/a"),
        state.join(SETTINGS),
        fixture.home.join(".claude.json"),
    ] {
        symlink(&secret, link).unwrap();
    }
    // By way of the store
    let detour = Path::new("/nix/store/../..").join(secret.strip_prefix("/").unwrap());
    symlink(detour, state.join("skills/b")).unwrap();
    symlink("/nix/store", state.join("skills/all")).unwrap();

    let section = fixture.section(false);
    for rule in &section.rules {
        if let Rule::File(file) | Rule::Cover(file) = rule {
            assert!(!file.content.starts_with(b"top-secret"), "{file:?}");
            assert!(!file.target.starts_with("/nix"), "{file:?}");
        }
    }
    assert!(section.has_warning("CLAUDE.md, skills/a, skills/all, and 1 more"));
    assert!(section.has_warning("Claude runs without them"));
    assert!(section.has_warning("because it is a link"));
}

#[test]
fn settings_cannot_name_other_files() {
    let fixture = Fixture::new();
    let settings = json!({
        "statusLine": { "type": "command", "command": "~/secrets/key" },
        "apiKeyHelper": format!("cat {}/secrets/key", fixture.home.display()),
    });
    fixture.write(".claude/settings.json", &settings.to_string());
    let section = fixture.section(false);
    assert!(section.has_warning("left out: apiKeyHelper, statusLine"));
    assert!(!section.rules.iter().any(|rule| matches!(
        rule,
        Rule::File(file) if file.content.starts_with(b"top-secret")
    )));
}

#[test]
fn settings_that_were_not_read_are_noticed() {
    let fixture = Fixture::new();
    let settings = fixture.home.join(".claude/settings.json");
    let state = fixture.home.join("states/a");
    let check = |problem: &str| {
        for (kept, effect) in [
            (Kept::WithUser, "Hooks may fail"),
            // These only get what hotdesk has read.
            (Kept::ForVms(&state), "Claude runs without them"),
            (Kept::Lost, "Claude runs without them"),
        ] {
            let section = fixture.section_kept(kept, None);
            assert!(section.has_warning(problem), "{:?}", section.warnings);
            assert!(section.has_warning(effect), "{:?}", section.warnings);
        }
    };
    let size = usize::try_from(MAX_SETTINGS).unwrap();
    fs::write(&settings, " ".repeat(size + 1)).unwrap();
    check("are too large");
    fs::remove_file(&settings).unwrap();
    // The VM sees this file.
    fixture.write("project/settings.json", "{}");
    symlink(fixture.home.join("project/settings.json"), &settings).unwrap();
    check("are a link to another folder");
}

#[test]
fn missing_variables_are_noticed() {
    let fixture = Fixture::new();
    fixture.write(
        ".claude/settings.json",
        r#"{"env": {"CLAUDE_CODE_USE_BEDROCK": "1"}}"#,
    );
    let section = fixture.section_with(
        false,
        &[
            ("AWS_SECRET_ACCESS_KEY", "top-secret"),
            ("CLAUDE_CODE_USE_BEDROCK", "1"),
            ("CLAUDE_CODE_SHELL_PREFIX", "top-secret"),
        ],
    );
    assert_eq!(section.warnings.len(), 2, "{:?}", section.warnings);
    assert!(section.has_warning("CLAUDE_CODE_USE_BEDROCK is set"));
    assert!(section.has_warning("CLAUDE_CODE_SHELL_PREFIX is not passed on"));
    assert!(!format!("{section:?}").contains("top-secret"));
}

#[test]
fn variables_that_the_user_has_named_are_not_missing() {
    let fixture = Fixture::new();
    fixture.write(
        ".claude/settings.json",
        r#"{"env": {"CLAUDE_CODE_USE_BEDROCK": "1"}}"#,
    );
    let environment = [
        ("CLAUDE_CODE_USE_BEDROCK", "1"),
        ("CLAUDE_CODE_SHELL_PREFIX", "wrapper"),
    ];
    for login in ["AWS_PROFILE", "CLAUDE_CODE_USE_BEDROCK"] {
        let named = [login, "CLAUDE_CODE_SHELL_PREFIX"].map(ToOwned::to_owned);
        let section = fixture.section_naming(false, &environment, &named);
        assert_eq!(section.warnings, [] as [String; 0]);
    }
}

#[test]
fn a_missing_folder_is_only_created_on_request() {
    let fixture = Fixture::new();
    let state = fixture.home.join(".claude");
    fs::remove_dir_all(&state).unwrap();
    // The rules are already those for the new folder.
    let rules = fixture.section(false).rules;
    assert!(!state.exists());
    assert!(create(&state).unwrap());
    assert!(!create(&state).unwrap());
    assert!(fixture.section(false).mount().is_some());
    assert_eq!(fixture.section(false).rules, rules);
}

#[test]
fn who_has_a_login_is_not_asked_for_it_again() {
    let fixture = Fixture::new();
    let state = |fixture: &Fixture, environment| {
        let section = fixture.section_with(false, environment);
        let content = section.content(Path::new("/home/agent/.claude.json"));
        String::from_utf8(content.unwrap().to_vec()).unwrap()
    };
    assert_eq!(state(&fixture, &[]), "{}");
    assert_eq!(state(&fixture, &[(TOKEN, "")]), "{}");
    let answered = r#"{"hasCompletedOnboarding":true}"#;
    assert_eq!(state(&fixture, &[(TOKEN, "x")]), answered);

    fixture.write(".claude/.credentials.json", "{}");
    assert_eq!(state(&fixture, &[]), answered);
    fixture.write(".claude.json", r#"{"theme":"light"}"#);
    let both = r#"{"hasCompletedOnboarding":true,"theme":"light"}"#;
    assert_eq!(state(&fixture, &[]), both);
    fixture.write(".claude.json", "no JSON");
    assert_eq!(state(&fixture, &[]), "no JSON");
}

#[test]
fn the_account_is_that_of_the_state() {
    let fixture = Fixture::new();
    let has_login = |is_named| {
        let account = fixture.section(is_named).account(&[]);
        account.unwrap().has_login
    };
    let login = r#"{"primaryApiKey": "top-secret"}"#;
    assert!(!has_login(false) && !has_login(true));
    fixture.write(".claude.json", login);
    assert!(has_login(false) && !has_login(true));
    fixture.write(".claude.json", "{}");
    fixture.write(".claude/.claude.json", login);
    assert!(!has_login(false) && has_login(true));
    fixture.write(
        ".claude/.credentials.json",
        r#"{"claudeAiOauth": {"a": 1}}"#,
    );
    assert!(has_login(false));
}

#[test]
fn nothing_is_said_about_the_account_without_the_settings() {
    let fixture = Fixture::new();
    let settings = fixture.home.join(".claude/settings.json");
    fixture.write(
        ".claude/.credentials.json",
        r#"{"claudeAiOauth": {"a": 1}}"#,
    );
    fixture.write("project/settings.json", "{}");
    symlink(fixture.home.join("project/settings.json"), &settings).unwrap();
    assert_eq!(fixture.section(false).account(&[]), None);
    fs::remove_file(&settings).unwrap();
    let large = " ".repeat(usize::try_from(MAX_SETTINGS).unwrap() + 1);
    fixture.write(".claude/settings.json", &large);
    assert_eq!(fixture.section(false).account(&[]), None);
    // Claude has none either.
    fs::remove_file(&settings).unwrap();
    symlink("missing", &settings).unwrap();
    assert!(fixture.section(false).account(&[]).is_some());
}

#[test]
fn trust_is_only_asked_for_once() {
    let mut fixture = Fixture::new();
    let target = Path::new("/home/agent/.claude.json");
    assert!(fixture.section(false).trust_question.is_some());
    // Then Claude keeps the answer itself.
    assert_eq!(fixture.section(true).trust_question, None);

    fixture.is_trusted = true;
    let section = fixture.section(false);
    assert_eq!(section.trust_question, None);
    let project = fixture.home.join("project");
    let answered =
        json!({ "projects": { project.to_str().unwrap(): { "hasTrustDialogAccepted": true } } });
    let content = section.content(target).unwrap();
    assert_eq!(content, answered.to_string().as_bytes());
    // The host is not told.
    assert!(!fixture.home.join(".claude.json").exists());

    fixture.is_trusted = false;
    fixture.write(".claude.json", &answered.to_string());
    assert_eq!(fixture.section(false).trust_question, None);
}

#[test]
fn an_api_on_the_host_itself_is_mentioned_once() {
    let fixture = Fixture::new();
    let url = "http://localhost:4000";
    let settings = json!({ "env": { "ANTHROPIC_BASE_URL": url } });
    fixture.write(".claude/settings.json", &settings.to_string());
    let section = fixture.section_with(false, &[("ANTHROPIC_BASE_URL", url)]);
    let [warning] = section.warnings.as_slice() else {
        panic!("{:?}", section.warnings);
    };
    assert!(warning.starts_with("ANTHROPIC_BASE_URL names this computer"));
}

#[test]
fn only_scripts_with_plain_names_are_copied() {
    let fixture = Fixture::new();
    for name in [
        "a.sh",
        "status-line.py",
        ".hidden.sh",
        "-a.sh",
        "a b.sh",
        "a;b.sh",
        "$a.sh",
        "ä.sh",
        "a.txt",
        "sh",
    ] {
        fixture.write(&format!(".claude/{name}"), "");
    }
    let found = scripts(&fixture.home.join(".claude"));
    assert_eq!(found, ["a.sh", "status-line.py"]);
}
