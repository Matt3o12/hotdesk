//! Runs real programs: `sysctl` of macOS, and programs that stand in for the helper.

use crate::Mac;
use hotdesk_vm::Backend;

#[test]
fn refuses_more_memory_than_the_host_has() {
    let result = Mac::new("helper".into()).check_resources(1, 1 << 40);
    assert!(result.is_err());
}

#[test]
fn a_helper_without_an_answer_is_no_yes() {
    let error = Mac::new("false".into()).check_nesting().unwrap_err();
    assert!(error.to_string().starts_with("false does not work"));
    assert!(Mac::new("/missing/helper".into()).check().is_err());
    assert!(Mac::new("true".into()).check().is_ok());
}

#[test]
fn the_reason_of_the_helper_is_passed_on() {
    // `ls` knows no file with this name.
    let error = Mac::new("ls".into()).check_translator().unwrap_err();
    assert!(error.to_string().contains("check-translator"), "{error}");
}
