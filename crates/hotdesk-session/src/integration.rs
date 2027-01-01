//! A start that fails before there is a VM, and the end of a session with a real process instead of the VM, and a shell
//! script instead of ssh. The script does what the test wants for each step, and only touches a temporary folder.

use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

use hotdesk_rules::{Access, COPIED, Cache, Finish, Kept, Mount, Plan, ServiceData};
use hotdesk_run::Run;
use hotdesk_running::Newcomer;
use hotdesk_ssh::Connection;
use hotdesk_vm::{Backend, Launch, Machine, Returning};

use crate::{
    Caches, DiskGone, Outcome, Question, Reach, Setup, Signals, Tools, UserSession,
    console::Console,
    ending::Step,
    run,
    storing::{Left, Storing, store},
    vm::Vm,
};

/// Much more than a step takes that does not hang, even on a busy computer
const LIMIT: Duration = Duration::from_secs(16);

const HANG: &str = "exec sleep 60";
/// What the script in the VM does if a service hangs, with the time that the host gives it
const SERVICE_HANGS: &str =
    "sleep \"$limit\"; echo '2 it took too long'; echo '0 ready'; echo '1 ready'";

/// What the VM does in each step
struct Steps {
    flush: &'static str,
    builds: &'static str,
    caches: &'static str,
}

const GOOD: Steps = Steps {
    flush: "echo 0",
    builds: ":",
    caches: "echo '0 ready'; echo '1 ready'; echo '2 ready'",
};

struct Ended {
    answer: Option<Vec<u8>>,
    /// What the user has read
    told: Vec<String>,
    /// The steps that were asked for, in this order
    asked: Vec<String>,
    /// The disks that were kept
    kept: Vec<String>,
    took: Duration,
}

fn plan() -> Plan {
    Plan {
        mounts: vec![Mount::same_path(Path::new("/project"), Access::Writable)],
        caches: ["caches", COPIED]
            .map(|key| Cache {
                name: key.into(),
                key: key.into(),
                target: Path::new("/project").join(key),
                within: "/project".into(),
                extension: None,
                file: None,
            })
            .into(),
        service_data: vec![ServiceData {
            name: "service",
            title: "the data",
            folder: "/data".into(),
            kept: &[],
            finish: "stop",
        }],
        finishes: vec![Finish {
            title: "the results",
            loss: "they have to be built again",
            is_needed: "true",
            script: "builds",
        }],
        ..Plan::default()
    }
}

/// Written by another process. Otherwise, one that another test starts could still have it open for writing, and nobody
/// can run it then.
fn write_ssh(folder: &Path, steps: &Steps) -> PathBuf {
    let ssh = folder.join("ssh");
    let Steps {
        flush,
        builds,
        caches,
    } = steps;
    let folder = folder.display();
    let script = format!(
        "#!/bin/sh
for script; do :; done
step() {{ echo \"$1\" >> '{folder}/asked'; }}
case $script in
  'sync -f '*) step flush; {flush} ;;
  question) step question; echo answer ;;
  builds) step builds; {builds} ;;
  limit=*) step caches; limit=${{script%%[!a-z0-9.=]*}}; limit=${{limit#*=}}; {caches} ;;
  *) step unknown ;;
esac
"
    );
    let mut command = Command::new("sh");
    command.args(["-c", "printf %s \"$1\" > \"$2\"; chmod +x \"$2\"", "sh"]);
    assert!(command.arg(script).arg(&ssh).status().unwrap().success());
    ssh
}

fn end(steps: &Steps, limit: Duration, signals: &Signals) -> Ended {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path();
    let root = Connection {
        ssh: write_ssh(path, steps),
        connect: "connect".into(),
        socket: "socket".into(),
        greeting: None,
        user: "root".into(),
    };
    let mut run = Run::create(&path.join("runs"), &|| false, &|_| Ok(Vec::new())).unwrap();
    let mut process = Command::new("sleep");
    let output = run.start_vm(process.arg("60")).unwrap();
    let mut vm = Vm {
        console: Console::new(output),
        run,
        signals,
        connection: root.clone(),
        root,
        deadline: Instant::now(),
        door: Arc::default(),
        _ports: None,
        _open: Vec::new(),
    };
    let disks = ["0", "1", "2"].map(|name| {
        let path = path.join(name);
        hotdesk_disk::create(&path, 16 << 20, Path::new("mke2fs")).unwrap();
        path
    });
    let kept = RefCell::default();
    let caches = Caches {
        open: &|_, _| Ok(()),
        keep: &|disk, _| {
            let name = match disk {
                Kept::Caches(key) => key,
                Kept::ServiceData(data) => data.name,
            };
            RefCell::<Vec<String>>::borrow_mut(&kept).push(name.to_owned());
            Ok(())
        },
    };
    let told = RefCell::default();
    let left = Left {
        plan: &plan(),
        question: Some(&Question {
            script: "question".as_ref(),
            answer: &|_| {},
        }),
        caches: &caches,
        disks: &disks,
        is_lost: false,
        tell: &|_, message| RefCell::<Vec<String>>::borrow_mut(&told).push(message.to_owned()),
    };
    let start = Instant::now();
    let mut storing = Storing::within(limit, "a test takes a moment");
    let answer = store(&left, &mut vm, &mut storing);
    let took = start.elapsed();
    let asked = fs::read_to_string(path.join("asked")).unwrap_or_default();
    Ended {
        answer,
        told: told.into_inner(),
        asked: asked.lines().map(str::to_owned).collect(),
        kept: kept.into_inner(),
        took,
    }
}

const ALL: [&str; 4] = ["flush", "question", "builds", "caches"];
const FOLDERS: &str = "the VM did not confirm that everything is stored. What programs have written last may be missing \
                       in your folders";

#[test]
fn everything_is_stored() {
    let signals = Signals::for_tests();
    let ended = end(&GOOD, LIMIT, &signals);
    assert_eq!(ended.asked, ALL);
    assert_eq!(ended.kept, ["caches", COPIED, "service"]);
    assert_eq!(ended.answer.unwrap(), b"answer\n");
    assert_eq!(ended.told, [""; 0]);
    assert_eq!(signals.step(), Step::CLEANING_UP);
}

#[test]
fn a_flush_that_fails_does_not_affect_the_rest() {
    let steps = Steps {
        flush: "exit 1",
        ..GOOD
    };
    let ended = end(&steps, LIMIT, &Signals::for_tests());
    assert_eq!(ended.asked, ALL);
    assert_eq!(ended.kept, ["caches", COPIED, "service"]);
    assert_eq!(ended.told, [FOLDERS]);
}

#[test]
fn one_cache_disk_that_is_lost_does_not_affect_the_others() {
    let steps = Steps {
        caches: "echo '0 ready'; echo '1 is in use'; echo '2 ready'",
        ..GOOD
    };
    let ended = end(&steps, LIMIT, &Signals::for_tests());
    assert_eq!(ended.kept, ["caches", "service"]);
    assert_eq!(
        ended.told,
        [
            "the caches of this session that new worktrees get a copy of are not saved: the VM could not finish them \
             (is in use). The next one starts with those from before"
        ]
    );
}

#[test]
fn caches_are_saved_if_everything_before_them_hangs() {
    let steps = Steps {
        flush: HANG,
        builds: HANG,
        caches: SERVICE_HANGS,
    };
    let signals = Signals::for_tests();
    let ended = end(&steps, LIMIT, &signals);
    assert_eq!(ended.asked, ALL);
    assert_eq!(ended.kept, ["caches", COPIED]);
    assert_eq!(
        ended.told,
        [
            FOLDERS,
            "the results is not saved completely: the VM has not finished in time. they have to be built again",
            "the data of this session are not saved: the VM could not finish them (it took too long). The next one \
             starts with those from before"
        ]
    );
    assert!(ended.took < LIMIT, "{:?}", ended.took);
    // The user already knows what is lost.
    assert_eq!(signals.step(), Step::CLEANING_UP);
}

#[test]
fn the_end_comes_even_if_everything_hangs() {
    let steps = Steps {
        flush: HANG,
        builds: HANG,
        caches: HANG,
    };
    let limit = Duration::from_secs(8);
    let ended = end(&steps, limit, &Signals::for_tests());
    assert_eq!(ended.kept, [""; 0]);
    let caches = "the caches and the data of this session are not saved: the VM has not finished in time. The next one \
                  starts with those from before";
    assert_eq!(ended.told.last().unwrap(), caches);
    assert!(ended.took >= limit, "{:?}", ended.took);
    // Ending the processes can take a moment.
    assert!(ended.took < limit * 3, "{:?}", ended.took);
}

#[test]
fn nothing_new_begins_once_the_user_has_quit() {
    let signals = Signals::for_tests();
    signals.begin_step(Step::storing(Some("the caches"), &[]));
    let before = signals.step();
    signals.force_exit();
    let ended = end(&GOOD, LIMIT, &signals);
    assert!(!ended.asked.iter().any(|step| step != "flush"));
    assert_eq!(ended.kept, [""; 0]);
    let all = [
        "may be missing in your folders, and they have to be built again",
        "should remember is lost",
        "the caches and the data of this session are not saved",
    ];
    assert_eq!(ended.told.len(), all.len(), "{:?}", ended.told);
    for (message, part) in ended.told.iter().zip(all) {
        assert!(message.contains(part), "{message}");
    }
    // The last message is about this.
    assert_eq!(signals.step(), before);
}

/// Never starts a VM.
struct NoVm;

impl Backend for NoVm {
    fn command(&self, _: &Machine) -> anyhow::Result<Launch> {
        Ok(Launch {
            command: Command::new("false"),
            open: Vec::new(),
        })
    }

    fn check(&self) -> anyhow::Result<()> {
        Ok(())
    }

    fn check_resources(&self, _: u32, _: u64) -> anyhow::Result<()> {
        Ok(())
    }

    fn check_nesting(&self) -> anyhow::Result<()> {
        Ok(())
    }

    fn check_translator(&self) -> anyhow::Result<()> {
        Ok(())
    }

    fn returning(&self) -> anyhow::Result<Returning> {
        Ok(Returning::Cheap)
    }
}

/// Starts a session whose disk with the system does not exist.
fn start_without_disk(folder: &Path, signals: &Signals) -> anyhow::Result<Outcome> {
    let setup = Setup {
        backend: &NoVm,
        tools: Tools {
            ssh: "ssh".into(),
            connect: "connect".into(),
            resize2fs: "resize2fs".into(),
        },
        cache: folder.join("cache"),
        kernel: "kernel".into(),
        image: folder.to_owned(),
        system: Some(folder.join("deleted")),
        reach: Reach::Only(Vec::new()),
        cpus: 1,
        memory_mib: 512,
        return_memory: false,
    };
    let session = UserSession {
        newcomer: Newcomer {
            name: None,
            project: "/project".into(),
            runs: "shell".to_owned(),
            system: String::new(),
            log: None,
        },
        command: vec!["true".into()],
        current: "/project".into(),
        plan: &Plan::default(),
        shared_variables: Vec::new(),
        programs: Vec::new(),
        nested: false,
        translator: None,
        ports: Vec::new(),
        paste: None,
        editor: None,
        caches: Caches {
            open: &|_, _| Ok(()),
            keep: &|_, _| Ok(()),
        },
        question: None,
    };
    run(&setup, &session, signals)
}

#[test]
fn a_signal_still_ends_the_next_start_if_a_disk_was_deleted() {
    let folder = tempfile::tempdir().unwrap();
    let signals = Signals::for_tests();
    // Without this file, the start fails for good.
    let error = start_without_disk(folder.path(), &signals).unwrap_err();
    assert!(!error.is::<DiskGone>());
    assert!(signals.is_ending());

    fs::write(folder.path().join("cmdline"), "").unwrap();
    let signals = Signals::for_tests();
    let error = start_without_disk(folder.path(), &signals).unwrap_err();
    assert!(error.is::<DiskGone>());
    assert!(!signals.is_ending());

    // Nobody starts again after a signal, so this is the end.
    signals.receive(2);
    let outcome = start_without_disk(folder.path(), &signals).unwrap();
    assert_eq!(outcome, Outcome::Stopped(2));
    assert!(signals.is_ending());
}
