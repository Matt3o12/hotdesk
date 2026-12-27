//! Runs real programs: `sysctl` of macOS, and `true` as a vfkit that says nothing.

use hotdesk_vfkit::Vfkit;
use hotdesk_vm::Backend;

#[test]
fn refuses_more_memory_than_the_host_has() {
    let result = Vfkit::new("vfkit".into()).check_resources(1, 1 << 40);
    // Other systems do not have the command that tells the amount.
    assert_eq!(result.is_err(), cfg!(target_os = "macos"));
}

#[test]
fn a_vfkit_without_an_answer_is_no_yes() {
    let vfkit = Vfkit::new("true".into());
    let error = vfkit.check_nesting().unwrap_err().to_string();
    let expected = "vfkit cannot tell whether this Mac runs VMs inside of a VM: no reason given";
    assert_eq!(error, expected);
    // An old macOS is refused before.
    let error = vfkit.check_translator().unwrap_err().to_string();
    assert!(error.contains("Rosetta"), "{error}");
}
