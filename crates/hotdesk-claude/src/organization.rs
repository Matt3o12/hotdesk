//! Limits that an organization has set for Claude Code on the host. The VM does not get them.

use std::path::Path;

/// Where an administrator of the host limits what Claude may do: on macOS, and on Linux.
const ORGANIZATION: [&str; 2] = ["Library/Application Support/ClaudeCode", "etc/claude-code"];
const ORGANIZATION_FILES: &[&str] = &[
    "CLAUDE.md",
    "managed-mcp.json",
    "managed-settings.d",
    "managed-settings.json",
];
/// macOS also has settings for all users, and in a folder with the name of a user for this one.
const PREFERENCES: &str = "Library/Managed Preferences";
const PREFERENCES_FILE: &str = "com.anthropic.claudecode.plist";

/// Only exists in hotdesk's VMs. If this is one, the files above are those of hotdesk.
const INSIDE: &str = "run/hotdesk";

/// Whether there are any. `system` is the root folder.
pub fn has_limits(system: &Path, home: &Path) -> bool {
    if system.join(INSIDE).exists() {
        return false;
    }
    let preferences = system.join(PREFERENCES);
    let own = home.file_name().map(|user| preferences.join(user));
    let preferences = own.into_iter().chain([preferences]);
    ORGANIZATION
        .iter()
        .flat_map(|folder| {
            ORGANIZATION_FILES
                .iter()
                .map(move |file| system.join(folder).join(file))
        })
        .chain(preferences.map(|folder| folder.join(PREFERENCES_FILE)))
        .any(|path| path.exists())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn limits_of_an_organization_are_noticed() {
        let home = Path::new("/Users/me");
        let system = tempfile::tempdir().unwrap();
        let system = system.path();
        let write = |path: &str| {
            let path = system.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        };
        let preferences = "Library/Managed Preferences";
        write(&format!("{preferences}/other/{PREFERENCES_FILE}"));
        assert!(!has_limits(system, home));
        write(&format!("{preferences}/me/{PREFERENCES_FILE}"));
        assert!(has_limits(system, home));
        assert!(!has_limits(system, Path::new("/Users/you")));
        for file in [
            "Library/Application Support/ClaudeCode/managed-mcp.json",
            "etc/claude-code/managed-settings.json",
        ] {
            write(file);
            assert!(has_limits(system, Path::new("/Users/you")), "{file}");
            fs::remove_file(system.join(file)).unwrap();
        }
        // In a VM, hotdesk itself has written them.
        write("etc/claude-code/managed-settings.json");
        fs::create_dir_all(system.join(INSIDE)).unwrap();
        assert!(!has_limits(system, home));
    }
}
