# Settings

Your settings, rules, skills, plugins, and MCP servers for Antigravity apply inside the VM as well. Unlike
[Claude's settings](../claude/settings.md), hotdesk does not adjust them. Apart from
[files in the Nix store](#files-from-the-nix-store), the VM uses the host's files directly, so changes made inside
the VM persist. Antigravity writes the chosen model, permissions, and [trusted projects](trust.md) back to its
settings file, and a copy would discard them after every session.

As a trade-off, hooks, status lines, and MCP servers that depend on host-only programs fail in the VM without a
warning from hotdesk.

## Permissions

hotdesk leaves Antigravity's permission prompts unchanged, except for files in folders exposed to the
[command sandbox](#command-sandbox). To skip prompts altogether, pass `--dangerously-skip-permissions`; the VM
still isolates the host as described in the [trust model](../../overview.md#trust-model).

## Command sandbox

Antigravity has a built-in sandbox for running commands. Although the VM already provides isolation, Antigravity's
`auto` mode—the default with a Google account—requires this sandbox, and without `auto` Antigravity prompts before
nearly every command. hotdesk therefore keeps the sandbox enabled and opens it up to the paths already available
inside the VM.

By default, the sandbox only exposes the starting directory and parts of the system. That would break Git in linked
worktrees and hide the dev shell's tools. To prevent this, hotdesk passes Antigravity temporary rules for:

- the project and its Git data
- the repository's other worktrees and all [mounted folders](../../vm/mounts.md)
- [caches](../../storage/caches/overview.md)
- Nix and the tools of the [dev shell](../../dev-shells/overview.md)
- [Docker](../../extensions/docker.md), when enabled

These rules include Git's hooks and configuration in `.git`, which Antigravity otherwise protects. An agent can use
them to run programs on your host, as described in [Git's safety](../../host-configuration/git.md#safety).

Paths that are read-only in the VM stay read-only in the sandbox. These rules apply only for the current session
and are never written to your settings file.

### Your own rules

Your `allow` and `deny` rules still apply, and `deny` overrides hotdesk's rules. If you deny write access to a
mounted folder, sandboxed commands can still read it; if you deny read access, the folder appears empty to them.

hotdesk's rules also apply to Antigravity's built-in file tools. While they are active, Antigravity edits files in
writable folders without prompting—even if one of your `ask` rules matches, and even if you switch to another mode
mid-session. Because of this, hotdesk only adds its rules when the sandbox may be active at startup:

- in `auto` mode, or when no mode is set and you sign in with a Google account
- when you enable the sandbox with `enableTerminalSandbox` or `--sandbox`

In all other cases, hotdesk adds no rules. Some organization accounts do not have `auto` mode, which hotdesk cannot
detect. To keep permission prompts for those accounts, set `agentMode` to `""` (the default mode).

If you pass `--settings` yourself, hotdesk merges its rules with yours, and your values take precedence. This only
works with inline JSON; if you pass a file path, hotdesk skips adding rules and warns you that the sandbox may hide
folders. It does the same if it cannot read your settings or if they contain an unusually large number of rules.

### Limits

- Sandboxed commands cannot use `sudo` or access the network directly. When a command needs either, Antigravity
  runs it outside the sandbox—either after its own check or after prompting you.
- The sandbox cannot contain a command determined to escape it. Because the VM trusts its users in Nix, a command
  can have Nix run a program outside the sandbox with network access; Docker allows the same when enabled. The VM
  itself still isolates the host.
- hotdesk does not add rules if you launch Antigravity manually inside `hotdesk shell`, or if a session starts
  without the sandbox and you switch to `auto` mode later. In both cases, the sandbox hides folders. To avoid this,
  start `hotdesk antigravity` in `auto` mode.
- Other locations remain hidden or read-only, including most of the VM's home directory and any
  [copied files](../../host-configuration/files.md) placed there.
- Antigravity cannot express a rule for a path containing `*` without matching other folders. hotdesk skips any
  such folder and warns you.

## Pagers

As for Claude, hotdesk sets `PAGER` and `GIT_PAGER` to `cat`, because Antigravity cannot scroll in a pager. Your
own [variables](../../host-configuration/variables.md#priority) override this.

## What Antigravity knows about the VM

Like every agent, Antigravity is informed that it is running in a VM and what persists across sessions.
hotdesk injects this as a VM-only rule without modifying any files on the host, leaving your own rules intact.
The rule is a file directly in `~/.gemini`, and changes to it are lost.

## Files from the Nix store

Files that are symlinks into the Nix store (for example, when managed by Home Manager) are copied into the VM
under the [same conditions](../claude/settings.md#files-from-the-nix-store) as Claude's. hotdesk never
writes a changed copy back, so changes to it are lost when the session ends. This includes answers to
[trust prompts](trust.md).

To keep changes, let Home Manager write a normal file instead of a symlink:

```nix
programs.antigravity-cli.mutableSettings = true;
```

## Later

- Network access in Antigravity's sandbox, together with the [network sandbox](../../networking/sandbox.md)
