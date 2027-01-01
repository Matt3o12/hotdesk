# Doctor

`hotdesk doctor` diagnoses issues with the host environment or configuration. It runs the same pre-flight
checks as starting a session without launching a VM, and reports all findings at once instead of stopping at
the first error.

It checks a session in the current folder against every enabled profile, honouring flags such as `--docker`.
When run outside a project, it checks everything that does not depend on one.

The built-in profile of an [agent](../agents/overview.md) that you have neither used nor configured is left out.
If that applies to all profiles, `doctor` checks the [default profile](../configuration/profiles.md#the-default-profile).

`doctor` is strictly read-only: it changes nothing, never prompts, and never prints secrets.

## Results

A **problem** would prevent a session from starting, and only problems cause `doctor` to fail. A **warning** is
something a session would mention or ignore. Everything else is reported as a **hint**.

Intentional user restrictions are not problems—for example, a profile that is disallowed in the current folder.
Likewise, a host that lacks support for an [extension](../extensions/overview.md) is only a problem if the
configuration requires it.

## What it checks in addition

Some issues do not prevent startup but can make a session unusable or require cleanup:

- low available disk space
- unreachable API endpoints for configured profiles (hotdesk opens a connection without sending data, and skips
  cloud provider endpoints). If the address comes from [project files](../configuration/project-files.md) that you have
  not accepted, hotdesk does not connect to it, and says so
- which profile `hotdesk` starts without a name: shown as a hint if there is none, or if hotdesk has chosen one that you
  have never used although you use another
- profiles with no stored login (hotdesk cannot verify whether a login is still valid, and never inspects the
  macOS Keychain)
- [agents](../agents/installing.md#download) that are not installed yet, and downloads and updates that failed
- unresponsive sessions and leftover state from crashed ones
- configured [ports](../networking/forwarding/overview.md#which-port-a-session-gets) that are already in use
- an [old version](../updates.md#noticing-an-old-version) of hotdesk, running sessions with another system than a new one
  would get, and failed or paused updates of the system
- a terminal that cannot show [dialogs](dialogs.md#during-a-session) during a session (this only checks the
  terminal running `doctor`, and only if pasting or the editor is turned on)
- whether VMs on Linux [return memory](../vm/overview.md#giving-memory-back) while they run, and if not, which setting
  of the host would change that, shown as a hint
- a Linux host that restricts [mounting many worktrees](../vm/platforms.md#many-worktrees): shown as a warning
  if the current project has more worktrees than hotdesk can mount, and as a hint otherwise
- an `EDITOR` or `VISUAL` in `[env]` that programs use instead of [your editor](../vm/editor.md#choosing-the-editor) on
  the host, shown as a hint
- [stored data](../storage/cleanup.md#cleaning-up) and
  [saved project group assignments](../configuration/project-groups.md#changing-an-answer) for folders that no
  longer exist

## Limits

Some issues only surface while preparing a VM or dev shell, and one error can mask others (for example, an
unreadable config file). A clean run is accurate for what it checked, but cannot guarantee a session will
succeed.

## Checking a file

```sh
hotdesk doctor --config config.toml
```

This validates a single file in isolation, always parsed as a
[global configuration file](../configuration/overview.md#global-file). You can pass a project config file too,
though `doctor` will not flag settings that are disallowed in project files, such as profiles. Because the
check does not depend on the local host or whether referenced paths exist, it can run during builds or CI, even
for a different target machine.
