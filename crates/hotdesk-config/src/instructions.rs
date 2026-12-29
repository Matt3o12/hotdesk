//! Which global instructions an agent gets in the VM.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::host_path::HostPath;

/// What a profile says instead of using the same as on the host
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Instructions {
    /// This file of the host
    File(PathBuf),
    Nothing,
}

/// The same as it is in the file
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged, expecting = "expected the path of a file, or false")]
pub enum InstructionsText {
    File(HostPath),
    #[serde(deserialize_with = "off")]
    Nothing(()),
}

fn off<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<(), D::Error> {
    if bool::deserialize(deserializer)? {
        return Err(serde::de::Error::custom("only false is possible"));
    }
    Ok(())
}

impl InstructionsText {
    pub fn resolve(&self, folder: &Path, home: &Path) -> Instructions {
        match self {
            Self::File(path) => Instructions::File(path.resolve(folder, home)),
            Self::Nothing(()) => Instructions::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_a_path_or_false() {
        #[derive(Deserialize)]
        struct Table {
            a: InstructionsText,
        }
        let read = |text: &str| {
            let table: Table = toml::from_str(&format!("a = {text}"))?;
            Ok::<_, toml::de::Error>(table.a.resolve(Path::new("/config"), Path::new("/home/me")))
        };
        let file = |path: &str| Instructions::File(path.into());
        assert_eq!(read("\"~/a.md\"").unwrap(), file("/home/me/a.md"));
        assert_eq!(read("\"a.md\"").unwrap(), file("/config/a.md"));
        assert_eq!(read("false").unwrap(), Instructions::Nothing);
        for wrong in ["true", "1", "\"\"", "[]"] {
            let error = read(wrong).unwrap_err().to_string();
            assert!(error.contains("the path of a file, or false"), "{error}");
        }
    }
}
