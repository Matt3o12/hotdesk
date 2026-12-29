use std::os::unix::fs::{PermissionsExt, symlink};

use tempfile::TempDir;

use super::*;

struct Host {
    folder: TempDir,
    states: States,
}

fn place(agent: &str, owner: Owner) -> Place {
    Place {
        owner,
        agent: agent.into(),
    }
}

fn global(agent: &str) -> Place {
    place(agent, Owner::Key(":global".into()))
}

#[expect(clippy::unnecessary_wraps, reason = "for `open`")]
fn nothing(_: &Path) -> Result<()> {
    Ok(())
}

impl Host {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let states = States::new(folder.path().join("a/states"));
        Self { folder, states }
    }

    fn create(&self, place: &Place) -> PathBuf {
        self.states.open(place, &nothing).unwrap();
        self.states.content(place)
    }

    fn delete(&self, place: &Place) -> Result<()> {
        self.states.delete(std::slice::from_ref(place), &|| Ok(()))
    }

    fn left(&self) -> Vec<String> {
        let entries = fs::read_dir(self.folder.path().join("a/states")).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        names.collect()
    }
}

#[test]
fn a_state_is_filled_once_and_kept() {
    let host = Host::new();
    let claude = global("claude");
    let fill = |folder: &Path| Ok(fs::write(folder.join("file"), "first")?);
    let content = host.states.content(&claude);
    assert!(!host.states.exists(&claude));
    drop(host.states.open(&claude, &fill).unwrap());
    fs::write(content.join("file"), "changed").unwrap();
    drop(host.states.open(&claude, &fill).unwrap());
    assert_eq!(fs::read(content.join("file")).unwrap(), b"changed");
    let mode = |path: &Path| path.metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&content), 0o700);
    assert_eq!(mode(content.parent().unwrap()), 0o700);

    let other = global("antigravity");
    assert_ne!(host.create(&other), content);
    assert!(!host.states.content(&other).join("file").exists());
}

#[test]
fn one_that_cannot_be_filled_does_not_exist() {
    let host = Host::new();
    let claude = global("claude");
    let fail = |folder: &Path| {
        fs::write(folder.join("half"), "")?;
        bail!("no")
    };
    assert!(host.states.open(&claude, &fail).is_err());
    assert_eq!(host.states.places().unwrap(), []);
    assert!(!host.create(&claude).join("half").exists());
    assert!(!host.left().contains(&NEW.to_owned()));
}

#[test]
fn shared_ones_come_first() {
    let host = Host::new();
    assert_eq!(host.states.list().unwrap(), []);
    let worktree = Owner::Worktree {
        project: "/a".into(),
        folder: "/tree".into(),
        is_copied: false,
    };
    let places = [
        global("claude"),
        place("claude", Owner::Profile("work".into())),
        place("claude", Owner::Project("/a".into())),
        place("claude", worktree),
        place("claude", Owner::Project("/b".into())),
    ];
    for place in places.iter().rev() {
        host.create(place);
    }
    // Files of the system do not matter.
    fs::write(host.states.folder.join(".DS_Store"), "").unwrap();
    assert_eq!(host.states.unknown().unwrap(), [] as [PathBuf; 0]);
    fs::create_dir(host.states.folder.join("v2-other")).unwrap();
    let moved = host.states.of(&places[0]);
    fs::create_dir(host.states.folder.join("moved")).unwrap();
    for name in [AGENT, "key"] {
        fs::copy(
            moved.join(name),
            host.states.folder.join("moved").join(name),
        )
        .unwrap();
    }
    assert_eq!(host.states.places().unwrap(), places);
    let unknown = ["moved", "v2-other"].map(|name| host.states.folder.join(name));
    assert_eq!(host.states.unknown().unwrap(), unknown);
}

#[test]
fn the_name_has_a_version() {
    let host = Host::new();
    let project = place("claude", Owner::Project("/work/a".into()));
    // printf 'claude\0/work/a' | openssl dgst -sha3-256
    let name = "v1-1a8889a33694fa8f15985183f4c3cf2b35eae51fdec5d028965f77acd8f17fa9";
    assert_eq!(
        host.create(&project),
        host.states.folder.join(name).join(CONTENT)
    );
}

#[test]
fn a_state_that_does_not_match_is_never_used_or_deleted() {
    let host = Host::new();
    let claude = global("claude");
    let content = host.create(&claude);
    let folder = content.parent().unwrap();
    for (file, wrong) in [("key", "other"), (AGENT, "antigravity")] {
        let right = fs::read(folder.join(file)).unwrap();
        fs::write(folder.join(file), wrong).unwrap();
        for result in [
            host.states.open(&claude, &nothing).map(drop),
            host.delete(&claude),
        ] {
            let error = result.unwrap_err().to_string();
            assert!(error.contains("does not say"), "{error}");
        }
        assert_eq!(host.states.places().unwrap(), []);
        assert!(content.exists());
        fs::write(folder.join(file), right).unwrap();
    }

    // A later version may have the state of another project, but nobody knows which one.
    fs::create_dir(host.states.folder.join("v2-a")).unwrap();
    host.create(&claude);
    let error = host.states.open(&global("antigravity"), &nothing);
    assert!(error.unwrap_err().to_string().contains("another version"));
    host.delete(&claude).unwrap();
    assert!(host.states.folder.join("v2-a").exists());
}

#[test]
fn a_used_one_stays_and_with_it_all_others() {
    let host = Host::new();
    let (used, free) = (global("claude"), global("antigravity"));
    host.create(&free);
    let sessions = [(); 2].map(|()| host.states.open(&used, &nothing).unwrap());
    let is_used = || {
        let list = host.states.list().unwrap();
        list.iter().map(|found| found.is_used).collect::<Vec<_>>()
    };
    assert_eq!(is_used(), [false, true]);
    let both = [free, used];
    for session in sessions {
        let error = host.states.delete(&both, &|| Ok(())).unwrap_err();
        assert!(error.to_string().contains("a session uses it"), "{error}");
        assert_eq!(host.states.places().unwrap().len(), 2);
        drop(session);
    }
    assert_eq!(is_used(), [false, false]);
    // A VM that nobody can end still writes to it.
    assert!(host.states.delete(&both, &|| bail!("stuck")).is_err());
    assert_eq!(host.states.places().unwrap().len(), 2);
    host.states.delete(&both, &|| Ok(())).unwrap();
    assert_eq!(host.left(), [LOCK]);
    host.states.delete(&both, &|| Ok(())).unwrap();
}

#[test]
fn no_session_starts_while_a_state_is_deleted() {
    let host = Host::new();
    let claude = global("claude");
    let content = host.create(&claude);
    fs::write(content.join("old"), "").unwrap();
    std::thread::scope(|scope| {
        let mut session = None;
        let start = std::cell::RefCell::new(&mut session);
        let states = &host.states;
        let place = &claude;
        let end_others = || {
            **start.borrow_mut() = Some(scope.spawn(move || states.open(place, &nothing)));
            std::thread::sleep(Duration::from_millis(50));
            Ok(())
        };
        states
            .delete(std::slice::from_ref(place), &end_others)
            .unwrap();
        let in_use = session.unwrap().join().unwrap().unwrap();
        // It has a new one, which nobody can delete.
        assert!(content.exists() && !content.join("old").exists());
        assert!(host.delete(&claude).is_err());
        drop(in_use);
    });
}

#[test]
fn links_are_never_followed() {
    let host = Host::new();
    let outside = host.folder.path().join("outside");
    fs::create_dir_all(outside.join("inner")).unwrap();
    fs::write(outside.join("inner/large"), vec![1; 1 << 20]).unwrap();
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o750)).unwrap();
    let claude = global("claude");
    let content = host.create(&claude);
    fs::create_dir_all(content.join("a/b")).unwrap();
    for link in ["link", "a/link", "a/b/link"] {
        symlink(&outside, content.join(link)).unwrap();
        symlink(
            outside.join("inner/large"),
            content.join(format!("{link}-file")),
        )
        .unwrap();
    }
    assert!(host.states.list().unwrap()[0].size.bytes < 1 << 20);
    host.delete(&claude).unwrap();

    // The folder itself, which a VM cannot replace
    let content = host.create(&claude);
    fs::remove_dir(&content).unwrap();
    symlink(&outside, &content).unwrap();
    assert!(host.states.list().unwrap()[0].size.bytes < 1 << 20);
    host.delete(&claude).unwrap();
    assert_eq!(host.left(), [LOCK]);
    assert_eq!(
        fs::read(outside.join("inner/large")).unwrap().len(),
        1 << 20
    );
    assert_eq!(
        outside.metadata().unwrap().permissions().mode() & 0o777,
        0o750
    );
}

#[test]
fn a_vm_cannot_prevent_the_deletion() {
    let host = Host::new();
    let claude = global("claude");
    let content = host.create(&claude);
    // No path to the last one is possible.
    let mut folder = rustix::fs::open(&content, rustix::fs::OFlags::RDONLY, 0.into()).unwrap();
    for _ in 0..2000 {
        rustix::fs::mkdirat(&folder, "deep", 0o700.into()).unwrap();
        folder = rustix::fs::openat(&folder, "deep", rustix::fs::OFlags::RDONLY, 0.into()).unwrap();
    }
    drop(folder);
    fs::create_dir_all(content.join("closed/inner")).unwrap();
    fs::write(content.join("closed/inner/file"), "").unwrap();
    for closed in ["closed/inner", "closed"] {
        fs::set_permissions(content.join(closed), fs::Permissions::from_mode(0o0)).unwrap();
    }
    assert!(!host.states.list().unwrap()[0].size.is_complete);
    host.delete(&claude).unwrap();
    assert_eq!(host.left(), [LOCK]);
}

#[test]
fn an_interrupted_deletion_can_be_finished() {
    let host = Host::new();
    host.states.finish_deletions().unwrap();
    let claude = global("claude");
    host.create(&claude);
    let interrupted = host.states.folder.join("deleted-x/content/a");
    fs::create_dir_all(&interrupted).unwrap();
    assert_eq!(host.states.places().unwrap().len(), 1);
    host.states.finish_deletions().unwrap();
    assert!(!host.left().contains(&"deleted-x".to_owned()));
    assert_eq!(host.states.places().unwrap().len(), 1);

    fs::create_dir_all(&interrupted).unwrap();
    host.delete(&claude).unwrap();
    assert_eq!(host.left(), [LOCK]);
}
