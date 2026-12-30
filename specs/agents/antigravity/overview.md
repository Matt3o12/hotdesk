# Antigravity

`hotdesk antigravity` launches Google's Antigravity CLI (`agy`) with your login, settings, and conversation
history. Alongside [Claude Code](../claude/overview.md), it provides access to both Gemini and Claude models
through a single Google account. Sessions can be resumed in a later VM.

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

## What is kept

In the VM, `~/.gemini` is a folder of its own, in which everything links to the state folder on the host. This
lets hotdesk add [information about the VM](settings.md#what-antigravity-knows-about-the-vm) without writing
it to the host. Existing files and everything in the subfolders behave as on the host. A new file or folder
directly in `~/.gemini` is lost with the VM.

[Files](../../host-configuration/files.md) and [caches](../../storage/overview.md) from hotdesk's configuration
cannot be placed in `~/.gemini`, as in Claude's folder. Put files into the state folder instead.

So that Antigravity can store its data, hotdesk creates the subfolders `antigravity-cli`, `antigravity`, and
`config` on the host if they are missing, also in an existing `~/.gemini`.

Antigravity keeps a few things elsewhere, and these are not shared with the VM: logins of plugins in
`~/.config/antigravity` are lost with the VM, and skills in `~/.agents/skills` on the host do not reach it.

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
Use a profile with a [state for VMs only](../state.md) to keep VM sessions isolated from the host.

Concurrent sessions sharing a state folder can overwrite each other's state; hotdesk does not coordinate
concurrent writes. For Antigravity, this can do more damage than for Claude Code: it keeps databases in the folder
that are only safe while all programs using them run on the same machine. A VM and the host—or two
VMs—are separate machines. A dedicated `state` folder isolates the VM from the host, but does not make concurrent
sessions safe.

Everything that Antigravity starts in the VM ends with the session, also in the background. Browser tools
require a browser in the VM, which the image does not include.

## Not tested yet

The tests use an API key and a mock of Google's service. What needs a Google account, or comes after accepting
Google's terms of service, relies on Antigravity's documentation:

- [trust prompts](trust.md), and whether the answer counts in later VMs and on the host
- `auto` mode, and how commands run outside Antigravity's [command sandbox](settings.md#command-sandbox). The
  tests enable the sandbox without `auto`; `auto` itself has only been tested manually

It is also untested whether Antigravity on the host can resume a session from a VM, which should work because
both use the same folder.

## Later

- Using a separate state folder by default if sharing `~/.gemini` with the host causes problems
