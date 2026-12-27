# Antigravity

**Planned, not yet implemented.**

`hotdesk antigravity` launches Google's Antigravity CLI (`agy`) with your login, settings, and conversation
history. Alongside [Claude Code](../claude/overview.md), it provides access to both Gemini and Claude models
through a single Google account. Sessions can be resumed in a later VM or directly on the host.

```sh
hotdesk antigravity             # start Antigravity in the current project
hotdesk antigravity --continue  # pass an option to Antigravity
```

To make this work, the VM mounts Antigravity's folder from the host. A
[profile](../../configuration/profiles.md) can specify a dedicated folder via `state`; otherwise, hotdesk uses
`~/.gemini`. Missing folders are created automatically. The folder cannot be reached through a symlink that the
VM could modify.

- [Installing](installing.md) covers how Antigravity is installed and how download verification differs from
  Claude Code.
- [Login](login.md) covers how Antigravity receives its credentials.
- [Settings](settings.md) covers which settings apply in the VM.
- [Trust](trust.md) covers how project trust prompts are handled across VMs.

## Models

You choose the model in Antigravity itself, using `/model` or `--model`. hotdesk does not track or restrict
available models, so new ones work without updating hotdesk.

Model availability depends on your Google account and plan. Google provides and bills the Claude models here, so
an Anthropic subscription or API key does not apply. Authenticating with a
[Gemini API key](login.md#gemini-api-key) only exposes Gemini models.

To use Claude models with an Anthropic account, run `hotdesk claude`.

## Limits

Antigravity shares `~/.gemini` with its desktop app and IDE extensions. The VM has write access to all of it: the
agent can read history from all of these tools and modify hooks or MCP servers that they later run on the host.
Use a [profile](../../configuration/profiles.md) with a dedicated `state` folder to keep VM sessions isolated from
the host.

Concurrent sessions sharing a state folder can overwrite each other's state; hotdesk does not coordinate
concurrent writes. For Antigravity, this can do more damage than for Claude Code: it keeps databases in the folder
that are only safe while all programs using them run on the same machine. A VM and the host—or two
VMs—are separate machines. A dedicated `state` folder isolates the VM from the host, but does not make concurrent
sessions safe.

Background processes that Antigravity starts—such as its shared server or remote control—stop when the session
ends. Browser tools require a browser in the VM, which the image does not include.

## Later

- Using a separate state folder by default if sharing `~/.gemini` with the host causes problems
