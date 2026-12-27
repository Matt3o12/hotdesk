//! Finds out whether a program is one for the VM, without running it.

use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};

use crate::{STORE, check_path};

/// Longer first lines of scripts are cut off by Linux as well.
const MAX_START: u64 = 256;

/// Linux follows no more scripts that are run by other scripts.
const MAX_SCRIPTS: usize = 5;

/// The first four bytes of programs for macOS.
const MACH_O: &[&[u8]] = &[
    b"\xca\xfe\xba\xbe",
    b"\xca\xfe\xba\xbf",
    b"\xce\xfa\xed\xfe",
    b"\xcf\xfa\xed\xfe",
];

/// The processors of programs for Linux
const AARCH64: u16 = 183;
const X86_64: u16 = 62;

/// VMs have the processor of the host.
const OURS: u16 = if cfg!(target_arch = "aarch64") {
    AARCH64
} else {
    X86_64
};

const REMEDY: &str =
    "The VM needs one for Linux, which 'pkgs.pkgsLinux' in Nix has under the same name";

/// Fails unless the package exists and has this program for the VM's system and processor.
pub fn check(package: &Path, program: &str) -> Result<()> {
    check_path(package)?;
    let name = package.display();
    ensure!(
        package.exists(),
        "the package {name} does not exist. Nix may have deleted it, or it was never built"
    );
    let mut path = package.join("bin").join(program);
    ensure!(
        path.exists(),
        "the package {name} does not contain the program bin/{program}"
    );
    for _ in 0..MAX_SCRIPTS {
        let start = start(&path).with_context(|| format!("cannot read {}", path.display()))?;
        match kind(&start) {
            Kind::Linux(OURS) => return Ok(()),
            Kind::Linux(other) => bail!(
                "the package {name} is for another processor ({}). The VM needs one for {}",
                processor(other),
                processor(OURS)
            ),
            Kind::MacOs => bail!("the package {name} is for macOS. {REMEDY}"),
            // Something of the VM. Nothing in the store says for which system the script is.
            Kind::Script(interpreter) if !interpreter.starts_with(STORE) => return Ok(()),
            Kind::Script(interpreter) => path = interpreter,
            Kind::Unknown => break,
        }
    }
    bail!("the program bin/{program} in the package {name} does not run on Linux")
}

fn processor(number: u16) -> String {
    match number {
        AARCH64 => "aarch64".to_owned(),
        X86_64 => "x86_64".to_owned(),
        other => format!("number {other}"),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Kind {
    /// With the number of the processor
    Linux(u16),
    MacOs,
    Script(PathBuf),
    Unknown,
}

fn start(path: &Path) -> Result<Vec<u8>> {
    let path = fs::canonicalize(path)?;
    ensure!(path.metadata()?.is_file(), "it is not a file");
    let mut start = Vec::new();
    File::open(path)?.take(MAX_START).read_to_end(&mut start)?;
    Ok(start)
}

fn kind(start: &[u8]) -> Kind {
    if MACH_O.iter().any(|magic| start.starts_with(magic)) {
        return Kind::MacOs;
    }
    if start.starts_with(b"\x7fELF") {
        // The fifth byte after that says how numbers are stored. Both processors use the same way.
        return match (start.get(5), start.get(18..20)) {
            (Some(1), Some(&[low, high])) => Kind::Linux(u16::from_le_bytes([low, high])),
            _ => Kind::Unknown,
        };
    }
    let line = start
        .strip_prefix(b"#!")
        .and_then(|line| line.split(|byte| *byte == b'\n').next())
        .and_then(|line| str::from_utf8(line).ok());
    match line.and_then(|line| line.split_whitespace().next()) {
        Some(interpreter) => Kind::Script(interpreter.into()),
        None => Kind::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_of_a_file_says_what_it_is() {
        let elf = |processor: u8| [b"\x7fELF\x02\x01\x01", &[0; 11][..], &[processor, 0]].concat();
        assert_eq!(kind(&elf(183)), Kind::Linux(AARCH64));
        assert_eq!(kind(&elf(62)), Kind::Linux(X86_64));
        assert_eq!(kind(b"\x7fELF"), Kind::Unknown);
        assert_eq!(kind(b"\xcf\xfa\xed\xfe\x0c\0\0\x01"), Kind::MacOs);
        let bash = "/nix/store/a-bash/bin/bash";
        for line in [format!("#!{bash}\n"), format!("#! {bash} -e\necho")] {
            assert_eq!(kind(line.as_bytes()), Kind::Script(bash.into()));
        }
        for start in ["", "#!", "#!\n", "echo"] {
            assert_eq!(kind(start.as_bytes()), Kind::Unknown, "{start}");
        }
    }

    #[test]
    fn a_missing_package_is_mentioned() {
        let path = Path::new("/nix/store/00000000000000000000000000000000-missing");
        let error = check(path, "a").unwrap_err().to_string();
        assert!(error.contains("does not exist"), "{error}");
    }
}
