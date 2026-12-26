# Claude Code

`hotdesk claude` launches Claude Code with your login, settings, and conversation history. Sessions can be
resumed in a later VM or directly on the host.

To make this work, the VM mounts Claude's configuration folder from the host. A
[profile](../../configuration/profiles.md) can specify a dedicated folder via `state`. Otherwise, the built-in
`claude` profile uses `CLAUDE_CONFIG_DIR` or `~/.claude`, and custom profiles default to `~/.claude`. Missing
folders are created automatically. The folder cannot be reached through a symlink that the VM could modify.

- [Login](login.md) covers how Claude receives its credentials.
- [Settings](settings.md) covers how host settings are adapted for the VM.
- [Trust](trust.md) covers how project trust prompts are handled across VMs.

## Limits

Because the VM has write access to Claude's configuration folder, the agent can read the full history and edit
files that later sessions—including Claude on the host—will load. Use a
[profile](../../configuration/profiles.md) with a dedicated `state` folder to keep VM sessions isolated from
the host.

Concurrent sessions sharing a state folder can overwrite each other's state; hotdesk does not coordinate
concurrent writes.

When neither `state` nor `CLAUDE_CONFIG_DIR` is set, Claude also uses `~/.claude.json`. The VM receives a copy
of this file (which may contain API keys), so changes Claude makes to it inside the VM are discarded on exit.
When a dedicated configuration folder is used, that file lives inside the folder and changes are preserved.
