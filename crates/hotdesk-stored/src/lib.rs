//! What all data has in common that hotdesk stores for projects, repositories and worktrees.
//!
//! It is in a file or folder with the name `v1-<hash>`. The version counts for the name and for what is stored there. The
//! hash has no secret in it, so everybody could create such a name. What it stands for is therefore stored as well, and has
//! to match, see [`Owner`].

mod files;
mod in_use;
mod lock;
mod missing;
mod owner;

use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

use sha3::{Digest, Sha3_256};

pub use crate::{
    files::{create_folder, entries, read, remove_file, write},
    in_use::{InUse, is_used},
    lock::{lock, open_lock, try_lock, wait_for_lock},
    missing::{Missing, is_gone},
    owner::Owner,
};

/// Of the names and of all formats that have no version of their own. Whoever changes it has to make sure that new
/// answers of the user also delete those of the versions before. Otherwise, an old permission could come back.
pub const VERSION: u32 = 1;

/// The name for data that belongs to this
pub fn name(text: &[u8]) -> String {
    name_in(VERSION, text)
}

/// The name for data that belongs to the folder with this full path
pub fn name_of(folder: &Path) -> String {
    name(folder.as_os_str().as_bytes())
}

/// The same for data whose format has a version of its own
pub fn name_in(version: u32, text: &[u8]) -> String {
    format!("v{version}-{:x}", Sha3_256::digest(text))
}

/// Whether this is a name from before there were versions. Such data is ignored, and stays until the user deletes it.
pub fn has_no_version(name: &OsStr) -> bool {
    let is_digit = |byte: &u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    name.len() == 64 && name.as_bytes().iter().all(is_digit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_have_a_version() {
        // printf /Users/you/code/shop/main | openssl dgst -sha3-256
        let expected = "v1-936f15eb976cef19ec8409e7e19f3bd62fc1b542a596fd621690184e4407c1d8";
        let found = name_of(Path::new("/Users/you/code/shop/main"));
        assert_eq!(found, expected);
        let other = name_in(2, b"/Users/you/code/shop/main");
        assert_eq!(other, expected.replace("v1", "v2"));
        assert!(!has_no_version(found.as_ref()));
        let old = "0123456789abcdef".repeat(4);
        assert!(has_no_version(old.as_ref()));
        for other in ["", "a", &"a".repeat(63), &old.to_uppercase()] {
            assert!(!has_no_version(other.as_ref()), "{other}");
        }
    }
}
