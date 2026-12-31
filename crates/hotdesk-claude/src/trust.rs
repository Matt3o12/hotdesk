//! Claude asks whether the user trusts a project before it uses the project's hooks and settings. It
//! keeps the answer in its own state, of which a VM may only have a copy.

use std::{ffi::OsString, path::Path};

use hotdesk_rules::quote;
use serde_json::{Map, Value, json};

const PROJECTS: &str = "projects";
const ANSWER: &str = "hasTrustDialogAccepted";

/// Whether the state has the answer for one of these folders. Claude may also accept an answer for a
/// folder above. Then it does not ask, so nothing is lost if this does not know.
pub fn is_answered(state: &Map<String, Value>, folders: [&Path; 2]) -> bool {
    folders.into_iter().any(|folder| {
        let answer = folder
            .to_str()
            .and_then(|folder| state.get(PROJECTS)?.get(folder)?.get(ANSWER));
        answer == Some(&Value::Bool(true))
    })
}

/// Enters the answer for a project that the user trusts. Leaves a state alone that looks different.
pub fn answer(state: &mut Map<String, Value>, project: &Path) {
    let Some(project) = project.to_str() else {
        return;
    };
    let projects = state.entry(PROJECTS).or_insert_with(|| json!({}));
    if let Some(projects) = projects.as_object_mut()
        && let Some(project) = projects
            .entry(project)
            .or_insert_with(|| json!({}))
            .as_object_mut()
    {
        project.insert(ANSWER.to_owned(), true.into());
    }
}

/// A script that prints `true` if the state in the VM has the answer for one of these folders.
pub fn question(state: &Path, folders: [&Path; 2]) -> OsString {
    // Strings of JSON are also strings of jq.
    let [project, repository] =
        folders.map(|folder| Value::from(folder.to_string_lossy()).to_string());
    // The question mark skips an entry that is no object.
    let filter =
        format!("[.{PROJECTS} | .[{project}], .[{repository}] | .{ANSWER}? == true] | any");
    let mut script = OsString::from("exec jq ");
    script.push(quote(filter.as_ref()));
    script.push(" ");
    script.push(quote(state.as_os_str()));
    script
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_trusted(state: &Value, project: &str) -> bool {
        let state = state.as_object().unwrap();
        is_answered(state, [Path::new(project), Path::new("/work/main")])
    }

    #[test]
    fn answers_count_for_the_project_and_its_repository() {
        let state = json!({ "projects": {
            "/work/a": { "hasTrustDialogAccepted": true },
            "/work/b": { "hasTrustDialogAccepted": false },
            "/work/c": {},
        }});
        assert!(is_trusted(&state, "/work/a"));
        for other in [
            "/work",
            "/work/ab",
            "/work/a/sub",
            "/work/b",
            "/work/c",
            "/work/d",
        ] {
            assert!(!is_trusted(&state, other), "{other}");
        }
        let main = json!({ "projects": { "/work/main": { "hasTrustDialogAccepted": true } } });
        assert!(is_trusted(&main, "/elsewhere/tree"));
        assert!(!is_trusted(&json!({ "projects": 1 }), "/work/a"));
    }

    #[test]
    fn an_answer_changes_nothing_else() {
        let project = Path::new("/work/a");
        let enter = |mut state: Value| {
            answer(state.as_object_mut().unwrap(), project);
            state
        };
        let trusted = json!({ "projects": { "/work/a": { "hasTrustDialogAccepted": true } } });
        assert_eq!(enter(json!({})), trusted);
        let state = json!({ "a": 1, "projects": { "/b": {}, "/work/a": { "mcpServers": {} } } });
        let expected = json!({ "a": 1, "projects": {
            "/b": {},
            "/work/a": { "mcpServers": {}, "hasTrustDialogAccepted": true },
        }});
        assert_eq!(enter(state), expected);
        for odd in [
            json!({ "projects": [] }),
            json!({ "projects": { "/work/a": 1 } }),
        ] {
            assert_eq!(enter(odd.clone()), odd);
        }
    }

    #[test]
    fn names_cannot_change_the_question() {
        let script = question(
            Path::new("/state"),
            [Path::new(r#"/it's "\(1)"#), Path::new("/main")],
        );
        let expected = concat!(
            r#"exec jq '[.projects | .["/it'\''s \"\\(1)"], .["/main"] "#,
            r"| .hasTrustDialogAccepted? == true] | any' '/state'",
        );
        assert_eq!(script.to_str().unwrap(), expected);
    }
}

#[cfg(test)]
mod integration {
    use super::*;

    #[test]
    fn the_question_finds_the_answer() {
        let folder = tempfile::tempdir().unwrap();
        let state = folder.path().join("it's \"$HOME\"");
        let ask = |content: &str| {
            std::fs::write(&state, content).unwrap();
            let folders = [Path::new(r#"/it's "\(1)"#), Path::new("/main")];
            let output = std::process::Command::new("sh")
                .arg("-c")
                .arg(question(&state, folders))
                .output()
                .unwrap();
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        let yes = json!({ "hasTrustDialogAccepted": true });
        for projects in [
            json!({ r#"/it's "\(1)"#: yes }),
            json!({ "/main": yes }),
            // Something odd next to it does not matter.
            json!({ r#"/it's "\(1)"#: 1, "/main": yes }),
        ] {
            assert_eq!(ask(&json!({ "projects": projects }).to_string()), "true");
        }
        for projects in [
            json!({}),
            json!({ "/other": yes }),
            json!({ "/main": { "hasTrustDialogAccepted": "true" } }),
            json!({ "/main": 1 }),
        ] {
            assert_eq!(ask(&json!({ "projects": projects }).to_string()), "false");
        }
        assert_eq!(ask("{}"), "false");
        for damaged in ["", "[]", "no JSON", r#"{"projects": []}"#] {
            assert_eq!(ask(damaged), "", "{damaged}");
        }
    }
}
