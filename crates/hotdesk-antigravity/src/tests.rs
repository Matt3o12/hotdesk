use super::*;
use hotdesk_rules::Plan;
use std::os::unix::fs::symlink;
use tempfile::TempDir;

/// A home folder with a secret, and a state folder that Antigravity has used.
struct Fixture {
    _folder: TempDir,
    home: PathBuf,
    state: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(folder.path()).unwrap();
        let state = home.join(".gemini");
        assert!(create(&state).unwrap());
        fs::create_dir(home.join("secrets")).unwrap();
        fs::write(home.join("secrets/key"), "top-secret").unwrap();
        Self {
            _folder: folder,
            home,
            state,
        }
    }

    fn write(&self, path: &str, content: &str) {
        let path = self.state.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn use_key(&self) {
        self.write(
            "antigravity-cli/settings.json",
            r#"{"modelProvider": "gemini"}"#,
        );
    }

    fn section(&self) -> Section {
        self.section_with(&[], &[])
    }

    fn section_with(&self, environment: &[(&str, &str)], named: &[&str]) -> Section {
        self.section_of(environment, named, Kept::WithUser, None)
    }

    fn section_of(
        &self,
        environment: &[(&str, &str)],
        named: &[&str],
        kept: Kept,
        instructions: Option<&str>,
    ) -> Section {
        let programs = Programs::new("/usr/bin/bash\n");
        let host = Host {
            home: &self.home,
            state: &self.state,
            kept,
            instructions,
            visible: match kept {
                Kept::WithUser => std::slice::from_ref(&self.state),
                _ => &[],
            },
            caches: &[],
            programs: &programs,
        };
        let environment = environment.iter();
        let environment = environment.map(|(name, value)| (name.into(), value.into()));
        let named: Vec<_> = named.iter().map(|name| (*name).to_owned()).collect();
        rules(&host, environment, &named).unwrap()
    }
}

impl Section {
    fn file(&self, name: &str) -> Option<String> {
        let target = Path::new("/home/agent/.gemini").join(name);
        self.rules.iter().find_map(|rule| match rule {
            Rule::File(file) if file.target == target => {
                Some(String::from_utf8(file.content.clone()).unwrap())
            }
            _ => None,
        })
    }

    fn destination(&self, path: impl AsRef<Path>) -> Option<&Path> {
        self.rules.iter().find_map(|rule| match rule {
            Rule::Link(link) if link.path == path.as_ref() => Some(link.destination.as_path()),
            _ => None,
        })
    }

    fn variable(&self, name: &str) -> Option<&OsStr> {
        self.rules.iter().find_map(|rule| match rule {
            Rule::Variable(other, value) if other == name => Some(value.as_os_str()),
            _ => None,
        })
    }
}

const MOUNT: &str = "/home/agent/.hotdesk/.gemini";
const NONE: [&str; 0] = [];

#[test]
fn the_folder_is_the_usual_one_or_that_of_the_profile() {
    let home = Path::new("/Users/me");
    let folder = |named| State::locate(home, named).unwrap().folder;
    assert_eq!(folder(None), Path::new("/Users/me/.gemini"));
    assert_eq!(folder(Some(Path::new("/a/b"))), Path::new("/a/b"));
}

#[test]
fn a_missing_folder_is_only_created_on_request() {
    let fixture = Fixture::new();
    let before = fixture.section().rules;
    fs::remove_dir_all(&fixture.state).unwrap();
    // The rules are already those for the new folder.
    assert_eq!(fixture.section().rules, before);
    assert!(!fixture.state.exists());
    assert!(create(&fixture.state).unwrap());
    // One that an older program has created gets what is missing.
    fs::remove_dir(fixture.state.join("config")).unwrap();
    assert!(!create(&fixture.state).unwrap());
    assert!(fixture.state.join("config").is_dir());
}

#[test]
fn creating_does_not_follow_links() {
    let fixture = Fixture::new();
    let config = fixture.state.join("config");
    fs::remove_dir(&config).unwrap();
    symlink(fixture.home.join("elsewhere"), &config).unwrap();
    assert!(!create(&fixture.state).unwrap());
    assert!(!fixture.home.join("elsewhere").exists());
}

#[test]
fn the_state_appears_through_links_next_to_the_rule() {
    let fixture = Fixture::new();
    fixture.write("hooks.json", "{}");
    let section = fixture.section();
    let mounts: Vec<_> = section
        .rules
        .iter()
        .filter_map(|rule| match rule {
            Rule::Mount(mount) => Some((mount.source.as_path(), mount.target.as_path())),
            _ => None,
        })
        .collect();
    assert_eq!(mounts, [(fixture.state.as_path(), Path::new(MOUNT))]);
    for name in ["antigravity", "antigravity-cli", "config", "hooks.json"] {
        let path = Path::new("/home/agent/.gemini").join(name);
        assert_eq!(
            section.destination(path),
            Some(&*Path::new(MOUNT).join(name))
        );
    }
    assert_eq!(section.destination(&fixture.state), Some(Path::new(MOUNT)));
    assert_eq!(section.destination("/home/agent/.gemini"), None);
    assert!(section.file("AGENTS.md").unwrap().contains("Linux VM"));

    // Nothing of it is left out, and no file would change the host.
    let links = section.rules.iter();
    let links = links.filter(|rule| matches!(rule, Rule::Link(_))).count();
    let plan = Plan::new(section.rules).unwrap();
    assert_eq!(plan.links.len(), links);
    assert_eq!(plan.files.len(), 1);
    assert_eq!(plan.covers, []);
}

#[test]
fn a_state_folder_of_a_profile_has_the_path_of_the_host_too() {
    let mut fixture = Fixture::new();
    fixture.state = fixture.home.join("state/work");
    create(&fixture.state).unwrap();
    let section = fixture.section();
    for path in [fixture.state.as_path(), Path::new("/home/agent/state/work")] {
        assert_eq!(section.destination(path), Some(Path::new(MOUNT)));
    }
}

#[test]
fn rules_of_the_user_still_apply() {
    let fixture = Fixture::new();
    fixture.write("AGENTS.md", "own");
    let section = fixture.section();
    assert_eq!(section.file("AGENTS.md"), None);
    assert!(
        section
            .destination("/home/agent/.gemini/AGENTS.md")
            .is_some()
    );
    assert!(!section.file("GEMINI.md").unwrap().contains("@["));

    // Both are taken, so one contains the other.
    fixture.write("GEMINI.md", "own");
    let section = fixture.section();
    let text = section.file("AGENTS.md").unwrap();
    assert!(text.ends_with(&format!("\n@[AGENTS.md]({MOUNT}/AGENTS.md)\n")));
    assert_eq!(section.destination("/home/agent/.gemini/AGENTS.md"), None);
    assert!(
        section
            .destination("/home/agent/.gemini/GEMINI.md")
            .is_some()
    );
}

/// Antigravity cuts off longer rules. This leaves some space for caches and a file of the user.
#[test]
fn the_rule_is_short_enough() {
    let kept = [
        (OWN_FILES, Kept::WithUser),
        (OWN_FILES_OF_VMS, Kept::ForVms(Path::new("/"))),
        (OWN_FILES_OF_VMS, Kept::Lost),
    ];
    for (own, kept) in kept {
        assert!(hotdesk_surroundings::text(own, kept, &[], None).len() < MAX_RULE);
    }
}

#[test]
fn links_do_not_lead_to_other_files() {
    let fixture = Fixture::new();
    let secret = fixture.home.join("secrets/key");
    for path in ["AGENTS.md", "config/mcp_config.json", "config/rules/a.md"] {
        let link = fixture.state.join(path);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(&secret, link).unwrap();
    }
    let settings = fixture.state.join("antigravity-cli/settings.json");
    symlink(&secret, &settings).unwrap();
    symlink("/nix/store", fixture.state.join("config/skills")).unwrap();
    let section = fixture.section();
    let [warning] = section.warnings.as_slice() else {
        panic!("{:?}", section.warnings);
    };
    let names = "AGENTS.md, antigravity-cli/settings.json, config/mcp_config.json, and 2 more";
    assert!(warning.ends_with(names), "{warning}");
    assert!(!format!("{:?}", section.rules).contains("top-secret"));
    let files = section.rules.iter();
    let files = files.filter(|rule| matches!(rule, Rule::File(_))).count();
    assert_eq!(files, 1);
    // Nobody knows what the settings say.
    assert_eq!(section.account(&[]), None);

    // The same with the folder around the settings
    let folder = fixture.state.join("antigravity-cli");
    fs::remove_dir_all(&folder).unwrap();
    fs::write(fixture.home.join("secrets/settings.json"), "{}").unwrap();
    symlink(fixture.home.join("secrets"), &folder).unwrap();
    assert_eq!(fixture.section().account(&[]), None);
}

#[test]
fn a_key_is_only_required_if_the_settings_ask_for_it() {
    let fixture = Fixture::new();
    let key = [("GEMINI_API_KEY", "top-secret")];
    fixture.section().check_login().unwrap();
    fixture.use_key();
    for environment in [&[][..], &[("GEMINI_API_KEY", "")]] {
        let section = fixture.section_with(environment, &[]);
        let error = section.check_login().unwrap_err().to_string();
        assert!(error.contains("GEMINI_API_KEY is not set"), "{error}");
        assert!(error.contains("antigravity-cli/settings.json"), "{error}");
    }
    let section = fixture.section_with(&key, &["GEMINI_API_KEY"]);
    section.check_login().unwrap();
    assert_eq!(section.warnings, NONE);
    assert_eq!(
        section.variable("GEMINI_API_KEY"),
        Some("top-secret".as_ref())
    );
}

#[test]
fn only_the_exact_name_asks_for_a_key() {
    let fixture = Fixture::new();
    for (settings, expected) in [
        ("\u{feff}{\"modelProvider\": \"gemini\"}", Provider::Key),
        (r#"{"modelProvider": "Gemini"}"#, Provider::Usual),
        (r#"{"modelProvider": 1}"#, Provider::Usual),
        (
            "// a comment\n{\"modelProvider\": \"gemini\"}",
            Provider::Usual,
        ),
        ("[]", Provider::Usual),
        ("", Provider::Usual),
    ] {
        fixture.write("antigravity-cli/settings.json", settings);
        assert_eq!(fixture.section().provider, expected, "{settings}");
    }
}

#[test]
fn a_key_that_does_not_count_is_noticed() {
    let fixture = Fixture::new();
    let key = [("GEMINI_API_KEY", "top-secret")];
    let section = fixture.section_with(&key, &["GEMINI_API_KEY"]);
    let [warning] = section.warnings.as_slice() else {
        panic!("{:?}", section.warnings);
    };
    assert!(warning.starts_with("Antigravity ignores GEMINI_API_KEY"));
    assert!(!warning.contains("top-secret"));
    // On the host, it can be there for other programs.
    assert_eq!(fixture.section_with(&key, &[]).warnings, NONE);
}

#[test]
fn an_api_on_the_host_itself_is_noticed() {
    let fixture = Fixture::new();
    let url = [
        ("GOOGLE_GEMINI_BASE_URL", "http://localhost:4000"),
        ("GEMINI_API_KEY", "x"),
    ];
    assert_eq!(fixture.section_with(&url, &[]).warnings, NONE);
    fixture.use_key();
    let warnings = fixture.section_with(&url, &[]).warnings;
    assert!(warnings[0].starts_with("GOOGLE_GEMINI_BASE_URL names this computer"));
}

#[test]
fn credentials_of_google_cloud_have_to_be_named() {
    let fixture = Fixture::new();
    let environment = [
        ("AGY_ADC_AUTH", "true"),
        ("GOOGLE_APPLICATION_CREDENTIALS", "top-secret"),
    ];
    let section = fixture.section_with(&environment, &[]);
    assert!(section.warnings[0].contains("Google Cloud"));
    assert_eq!(section.variable("GOOGLE_APPLICATION_CREDENTIALS"), None);
    let named = fixture.section_with(&environment, &["GOOGLE_CLOUD_PROJECT"]);
    assert_eq!(named.warnings, NONE);
    let off = fixture.section_with(&[("AGY_ADC_AUTH", "false")], &[]);
    assert_eq!(off.warnings, NONE);
}

#[test]
fn nothing_waits_in_a_pager() {
    let section = Fixture::new().section();
    for name in ["PAGER", "GIT_PAGER"] {
        assert_eq!(section.variable(name), Some("cat".as_ref()));
    }
}

#[test]
fn the_updater_is_always_off() {
    let fixture = Fixture::new();
    let section = fixture.section_with(&[("AGY_CLI_DISABLE_AUTO_UPDATE", "false")], &[]);
    let value = section.variable("AGY_CLI_DISABLE_AUTO_UPDATE");
    assert_eq!(value, Some("true".as_ref()));
}

#[test]
fn a_login_is_found_in_the_state() {
    let fixture = Fixture::new();
    let has_login = || fixture.section().account(&[]).unwrap().has_login;
    assert!(!has_login());
    fixture.write("antigravity-cli/antigravity-oauth-token", "x");
    assert!(has_login());
}

#[test]
fn it_is_known_which_variables_belong_to_antigravity() {
    for name in [
        "AGY_CLI_X",
        "ANTIGRAVITY_X",
        "GEMINI_API_KEY",
        "GOOGLE_GEMINI_BASE_URL",
    ] {
        assert!(decides(name), "{name}");
    }
    assert!(!decides("GOOGLE_CLOUD_PROJECT") && !decides("ANTHROPIC_API_KEY"));
    for pattern in ["GEMINI_API_*", "GOOGLE_*", "A*"] {
        assert!(overlaps(pattern), "{pattern}");
    }
    assert!(!overlaps("RUST_*") && !overlaps("CLAUDE*"));
}

#[test]
fn too_many_entries_are_a_warning() {
    let fixture = Fixture::new();
    let count = fs::read_dir(&fixture.state).unwrap().count();
    for number in count..MAX_ENTRIES {
        // They come before the folders that Antigravity needs.
        fixture.write(&format!("a{number:03}"), "");
    }
    assert_eq!(fixture.section().warnings, NONE);
    fixture.write("a", "");
    fixture.write("z", "");
    for name in READ {
        fixture.write(name, "");
    }
    let section = fixture.section();
    assert!(section.warnings[0].contains("the first 200"));
    let is_there = |name: &str| {
        let path = Path::new("/home/agent/.gemini").join(name);
        section.destination(path).is_some()
    };
    assert!(is_there("a") && !is_there("z"));
    // The rule for the VM has the name of the first.
    for name in FOLDERS.iter().chain(&READ[1..]) {
        assert!(is_there(name), "{name}");
    }
}

#[test]
fn an_agent_cannot_escape_with_the_name_of_a_file() {
    let fixture = Fixture::new();
    let names = [
        "it's",
        "\"",
        "'; touch a; '",
        "$(touch a)",
        "line\nbreak\n",
        "-rf",
        "...",
        "~",
        "a b",
        "\\",
    ];
    #[cfg_attr(
        not(target_os = "linux"),
        expect(unused_mut, reason = "only Linux adds a name")
    )]
    let mut names: Vec<_> = names.map(OsString::from).into();
    // Other systems do not allow this.
    #[cfg(target_os = "linux")]
    names.push(std::os::unix::ffi::OsStringExt::from_vec(
        b"\xff'\xfe".to_vec(),
    ));
    for name in &names {
        fs::write(fixture.state.join(name), "").unwrap();
    }
    let section = fixture.section();
    let folder = Path::new("/home/agent/.gemini");
    for name in &names {
        let destination = section.destination(folder.join(name));
        assert_eq!(destination, Some(Path::new(MOUNT).join(name).as_path()));
    }
    let plan = Plan::new(section.rules).unwrap();
    let links = plan.links.iter();
    let links = links.filter(|link| link.path.parent() == Some(folder));
    assert_eq!(links.count(), names.len() + FOLDERS.len());
}

const STAGED: &str = "/home/agent/.hotdesk/from-host";

#[test]
fn a_state_for_vms_gets_copies_of_what_the_user_has_written() {
    let fixture = Fixture::new();
    fixture.use_key();
    fixture.write("antigravity-cli/antigravity-oauth-token", "a token");
    fixture.write("config/skills/a/SKILL.md", "a skill");
    fixture.write("config/AGENTS.md", "found by others");
    fixture.write("plugins/a", "installed");
    let folder = fixture.home.join("states/a");
    let key = &[("GEMINI_API_KEY", "key")];
    for (kept, files) in [(Kept::ForVms(&folder), STAGED), (Kept::Lost, "")] {
        let section = fixture.section_of(key, &[], kept, Some("be brief"));
        let file = |name: &str| section.file(Path::new(files).join(name).to_str().unwrap());
        assert_eq!(file("config/skills/a/SKILL.md").unwrap(), "a skill");
        assert_eq!(file("config/hooks.json").unwrap(), "{}");
        assert!(section.file("AGENTS.md").unwrap().contains("Debian"));
        assert_eq!(section.file("GEMINI.md").unwrap(), "be brief");
        assert!(!section.has_token);
        assert_eq!(section.provider, Provider::Key);
        for rule in &section.rules {
            if let Rule::File(file) = rule {
                let content = String::from_utf8_lossy(&file.content);
                for wrong in ["a token", "found by others", "installed"] {
                    assert!(!content.contains(wrong), "{file:?}");
                }
            }
        }
        let is_kept = kept != Kept::Lost;
        let settings = r#"{"modelProvider":"gemini"}"#.to_owned();
        let first = section.file("antigravity-cli/settings.json");
        assert_eq!(first, (!is_kept).then_some(settings));
        let usual = "/home/agent/.gemini";
        assert_eq!(
            section.destination(format!("{usual}/skills")).is_some(),
            is_kept
        );
        assert_eq!(section.destination(format!("{usual}/GEMINI.md")), None);
        let place = if is_kept { MOUNT } else { usual };
        assert_eq!(section.destination(&fixture.state), Some(Path::new(place)));
        Plan::new(section.rules).unwrap();
        // Without a key, the user can log in.
        let section = fixture.section_of(&[], &[], kept, None);
        assert_eq!(section.provider, Provider::Usual);
    }
}

#[test]
fn a_new_state_for_vms_is_filled() {
    let fixture = Fixture::new();
    fixture.use_key();
    let folder = fixture.home.join("other");
    fill(&folder, &fixture.state, true).unwrap();
    let settings = fs::read_to_string(folder.join("antigravity-cli/settings.json")).unwrap();
    assert_eq!(settings, r#"{"modelProvider":"gemini"}"#);
    assert!(folder.join("config").is_dir());
}

#[test]
fn other_instructions_replace_those_of_the_state() {
    let fixture = Fixture::new();
    for name in INSTRUCTIONS {
        fixture.write(name, "for the host");
    }
    for instructions in ["for the VM", ""] {
        let section = fixture.section_of(&[], &[], Kept::WithUser, Some(instructions));
        for name in RULES {
            assert_eq!(
                section.destination(format!("/home/agent/.gemini/{name}")),
                None
            );
        }
        assert!(section.file("AGENTS.md").unwrap().contains("Debian"));
        let users = Some(instructions.to_owned()).filter(|text| !text.is_empty());
        assert_eq!(section.file("GEMINI.md"), users);
        let script = section.rules.iter().find_map(|rule| match rule {
            Rule::Script(script) => Some(script.as_str()),
            _ => None,
        });
        assert!(
            script
                .unwrap()
                .contains(&format!("{MOUNT}/config/AGENTS.md"))
        );
        assert_eq!(section.warnings, [""; 0]);
    }
    let long = "a".repeat(MAX_RULE + 1);
    let section = fixture.section_of(&[], &[], Kept::WithUser, Some(&long));
    assert_eq!(section.warnings.len(), 1);
}
