//! What arrives in the VM, with a Bash of this computer instead of the one there, and a shell script instead of ssh.

use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::PermissionsExt,
    },
    path::PathBuf,
    process::Command,
};

use crate::{Connection, PREFIX, Program};

fn connection(ssh: impl Into<PathBuf>) -> Connection {
    Connection {
        ssh: ssh.into(),
        connect: "connect".into(),
        socket: "/ssh.sock".into(),
        greeting: None,
        user: "agent".into(),
    }
}

/// Runs the script of [`Connection::command`] in Bash, as in the VM, with what ssh would pass on. The command shows the
/// variable `name`.
fn received(variables: &[(&str, &[u8])], name: &str) -> (Vec<u8>, String) {
    let variables = variables.iter();
    let program = Program {
        command: ["printenv", name].map(OsString::from).into(),
        environment: variables
            .map(|(name, value)| ((*name).to_owned(), OsString::from_vec(value.to_vec())))
            .collect(),
        ..Program::default()
    };
    let ssh = connection("ssh").command(&program, None).unwrap();
    let passed_on = ssh.get_envs().filter_map(|(name, value)| {
        let is_for_the_vm = name.as_bytes().starts_with(PREFIX.as_bytes());
        is_for_the_vm.then_some((name, value?))
    });
    let output = Command::new("bash")
        .args([OsStr::new("-c"), ssh.get_args().last().unwrap()])
        .env_clear()
        .env("PATH", env::var_os("PATH").unwrap())
        .envs(passed_on)
        .output()
        .unwrap();
    let mut value = output.stdout;
    assert_eq!(value.pop(), Some(b'\n'), "{name} is missing");
    (value, String::from_utf8(output.stderr).unwrap())
}

#[test]
fn any_value_arrives_in_the_vm() {
    let long = vec![b'a'; 100_000];
    for value in [
        b"".as_slice(),
        b" a  b ",
        b"two\nlines\n\n",
        b"it's \"$HOME\" `id` $(id) \\ * ~ %",
        b"\xff\xfe",
        &long,
    ] {
        let found = received(&[("A", value), ("B", b"b")], "A");
        assert_eq!(found, (value.to_vec(), String::new()));
    }
}

#[test]
fn names_that_belong_to_the_shell_arrive_as_well() {
    // Bash refuses to change some of them, and others would be lost.
    for name in ["UID", "EUID", "OPTARG", "GROUPS", "FUNCNAME", "PIPESTATUS"] {
        let found = received(&[(name, b"x y")], name);
        assert_eq!(found, (b"x y".to_vec(), String::new()), "{name}");
    }
    // It has its own values for these. Some would end a script that sets them to this one.
    for name in [
        "OPTIND",
        "HISTCMD",
        "SRANDOM",
        "PPID",
        "BASH_VERSINFO",
        "IFS",
    ] {
        let found = received(&[(name, b"x y"), ("A", b"1")], "A");
        assert_eq!(found, (b"1".to_vec(), String::new()), "{name}");
    }
}

#[test]
fn ssh_never_gets_a_variable_under_its_name() {
    let names = ["LC_ALL", "LOCPATH", "ENV", "MallocLogFile", "A"];
    let program = Program {
        command: vec!["true".into()],
        environment: names.map(|name| (name.to_owned(), "secret".into())).into(),
        ..Program::default()
    };
    let folder = tempfile::tempdir().unwrap();
    let stand_in = folder.path().join("ssh");
    fs::write(&stand_in, "#!/bin/sh\nenv").unwrap();
    fs::set_permissions(&stand_in, fs::Permissions::from_mode(0o755)).unwrap();
    let mut ssh = connection(&stand_in).command(&program, None).unwrap();
    let output = String::from_utf8(ssh.output().unwrap().stdout).unwrap();
    let secrets = output
        .lines()
        .filter_map(|line| line.strip_suffix("=secret"));
    let mut found: Vec<_> = secrets.collect();
    found.sort_unstable();
    let mut expected = names.map(|name| format!("FOR_THE_VM_{name}"));
    expected.sort_unstable();
    assert_eq!(found, expected);
}

#[test]
fn names_like_those_on_the_way_do_not_start_the_shell_for_ever() {
    let variables = [
        ("FOR_THE_VM_A", b"1".as_slice()),
        ("FOR_THE_VM_", b"2"),
        ("A", b"3"),
    ];
    for (name, value) in variables {
        assert_eq!(
            received(&variables, name),
            (value.to_vec(), String::new()),
            "{name}"
        );
    }
}
