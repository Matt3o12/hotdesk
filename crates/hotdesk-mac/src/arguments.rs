//! Writes a VM as arguments for the helper, and reads it again. Paths can contain anything.

use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
};

use anyhow::{Context, Result, bail};
use hotdesk_vm::{Channel, Direction, Disk, Group, Machine, Share};

pub fn write(machine: &Machine) -> Vec<OsString> {
    let mut all: Vec<OsString> = vec![
        "--owner".into(),
        machine.owner.clone().into(),
        "--kernel".into(),
        machine.kernel.clone().into(),
        "--cmdline".into(),
        machine.cmdline.clone().into(),
        "--cpus".into(),
        machine.cpus.to_string().into(),
        "--memory".into(),
        machine.memory_mib.to_string().into(),
    ];
    let mut add = |parts: &[&OsStr]| all.extend(parts.iter().map(|part| (*part).to_owned()));
    for disk in &machine.disks {
        let serial = disk.serial.as_deref().unwrap_or_default();
        add(&["--disk".as_ref(), serial.as_ref(), disk.path.as_ref()]);
    }
    for channel in &machine.channels {
        let option = match channel.direction {
            Direction::ToVm => "--to-vm",
            Direction::ToHost => "--to-host",
        };
        let port = channel.port.to_string();
        add(&[option.as_ref(), port.as_ref(), channel.socket.as_ref()]);
    }
    for share in &machine.shares {
        let option = if share.read_only { "--read" } else { "--write" };
        add(&[option.as_ref(), share.tag.as_ref(), share.folder.as_ref()]);
    }
    if let Some(group) = &machine.group {
        add(&["--group".as_ref(), group.tag.as_ref()]);
        for (name, folder) in &group.folders {
            add(&["--in-group".as_ref(), name.as_ref(), folder.as_ref()]);
        }
    }
    if let Some(port) = machine.clock_port {
        add(&["--clock".as_ref(), port.to_string().as_ref()]);
    }
    if let Some(tag) = machine.translator {
        add(&["--rosetta".as_ref(), tag.as_ref()]);
    }
    if machine.nested {
        add(&["--nested".as_ref()]);
    }
    all
}

pub fn read(arguments: impl IntoIterator<Item = OsString>) -> Result<Machine> {
    let mut machine = Machine {
        owner: PathBuf::new(),
        kernel: PathBuf::new(),
        cmdline: String::new(),
        cpus: 1,
        memory_mib: 0,
        // Not possible here
        return_memory: false,
        disks: Vec::new(),
        channels: Vec::new(),
        shares: Vec::new(),
        group: None,
        clock_port: None,
        nested: false,
        translator: None,
    };
    let mut arguments = arguments.into_iter();
    while let Some(option) = arguments.next() {
        let mut next = || arguments.next().context("an argument is missing");
        let text = |value: OsString| value.into_string().ok().context("this is no text");
        match option.to_str().unwrap_or_default() {
            "--owner" => machine.owner = next()?.into(),
            "--kernel" => machine.kernel = next()?.into(),
            "--cmdline" => machine.cmdline = text(next()?)?,
            "--cpus" => machine.cpus = text(next()?)?.parse()?,
            "--memory" => machine.memory_mib = text(next()?)?.parse()?,
            "--disk" => machine.disks.push(Disk {
                serial: Some(text(next()?)?).filter(|serial| !serial.is_empty()),
                path: next()?.into(),
            }),
            direction @ ("--to-vm" | "--to-host") => machine.channels.push(Channel {
                direction: if direction == "--to-vm" {
                    Direction::ToVm
                } else {
                    Direction::ToHost
                },
                port: text(next()?)?.parse()?,
                socket: next()?.into(),
            }),
            access @ ("--read" | "--write") => machine.shares.push(Share {
                read_only: access == "--read",
                tag: text(next()?)?,
                folder: next()?.into(),
            }),
            "--group" => {
                machine.group = Some(Group {
                    tag: text(next()?)?,
                    folders: Vec::new(),
                });
            }
            "--in-group" => {
                let folder = (text(next()?)?, next()?.into());
                let group = machine.group.as_mut().context("there is no group")?;
                group.folders.push(folder);
            }
            "--clock" => machine.clock_port = Some(text(next()?)?.parse()?),
            // The process has only one VM.
            "--rosetta" => machine.translator = Some(text(next()?)?.leak()),
            "--nested" => machine.nested = true,
            _ => bail!("unknown option {}", option.display()),
        }
    }
    Ok(machine)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_gets_lost() {
        let machine = Machine {
            owner: "/run/lock".into(),
            kernel: "/a, \"kernel\"".into(),
            cmdline: "a=\"b c\"".into(),
            cpus: 2,
            memory_mib: 2048,
            return_memory: false,
            disks: vec![
                Disk {
                    path: "/root".into(),
                    serial: None,
                },
                Disk {
                    path: "/cache".into(),
                    serial: Some("cache-0".into()),
                },
            ],
            channels: vec![
                Channel {
                    direction: Direction::ToVm,
                    port: 22,
                    socket: "/ssh".into(),
                },
                Channel {
                    direction: Direction::ToHost,
                    port: 80,
                    socket: "/net".into(),
                },
            ],
            shares: vec![
                Share {
                    tag: "a".into(),
                    folder: "/--read".into(),
                    read_only: true,
                },
                Share {
                    tag: "b".into(),
                    folder: "/b".into(),
                    read_only: false,
                },
            ],
            group: Some(Group {
                tag: "many".into(),
                folders: vec![("0".into(), "/a".into()), ("7".into(), "/b c".into())],
            }),
            clock_port: Some(5),
            nested: true,
            translator: Some("rosetta"),
        };
        let again = read(write(&machine)).unwrap();
        assert_eq!(format!("{again:?}"), format!("{machine:?}"));

        for wrong in [&["--unknown"][..], &["--cpus"], &["--cpus", "x"]] {
            assert!(read(wrong.iter().map(Into::into)).is_err(), "{wrong:?}");
        }
    }
}
