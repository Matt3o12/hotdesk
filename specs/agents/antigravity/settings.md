# Settings

Your settings, rules, skills, plugins, and MCP servers for Antigravity apply inside the VM as well. Unlike
[Claude's settings](../claude/settings.md), hotdesk does not adjust them. Apart from
[files in the Nix store](#files-from-the-nix-store), the VM uses the host's files directly, so changes made inside
the VM persist. Antigravity writes the chosen model, permissions, and [trusted projects](trust.md) back to its
settings file, and a copy would discard them after every session.

As a trade-off, hooks, status lines, and MCP servers that depend on host-only programs fail in the VM without a
warning from hotdesk.

## Permissions and the sandbox

hotdesk leaves both Antigravity's permission prompts and its built-in command sandbox unchanged. The VM already
isolates commands, but Antigravity's documentation says that its `auto` mode requires the sandbox. `auto` mode is
not available with an API key.

According to the documentation, commands inside the sandbox cannot access the network or modify the system, even
though the VM allows both. When a command needs either, Antigravity runs it outside the sandbox or prompts you
first, depending on its permission mode. Neither this nor `auto` mode is [tested yet](overview.md#not-tested-yet).
To skip prompts, pass `--dangerously-skip-permissions`; the VM still isolates the host as described in the
[trust model](../../overview.md#trust-model).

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
