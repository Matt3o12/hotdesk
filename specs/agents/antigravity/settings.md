# Settings

**Planned, not yet implemented.**

Your settings, rules, skills, plugins, and MCP servers for Antigravity apply inside the VM as well. Unlike
[Claude's settings](../claude/settings.md), hotdesk does not adjust them. Apart from
[files in the Nix store](#files-from-the-nix-store), the VM uses the host's files directly, so changes made inside
the VM persist. Antigravity writes the chosen model, permissions, and [trusted projects](trust.md) back to its
settings file, and a copy would discard them after every session.

As a trade-off, hooks, status lines, and MCP servers that depend on host-only programs fail in the VM without a
warning from hotdesk.

## Permissions and the sandbox

hotdesk leaves both Antigravity's permission prompts and its built-in command sandbox unchanged. Although the VM
already isolates commands, Antigravity's `auto` mode requires the sandbox; disabling it would force a prompt
before every command.

Commands inside Antigravity's sandbox cannot access the network or modify the system, even though the VM allows
both. When a command needs either, Antigravity falls back to running it outside the sandbox—or prompts you first,
depending on its permission mode. To skip prompts, pass `--dangerously-skip-permissions`; the VM still isolates
the host as described in the [trust model](../../overview.md#trust-model).

## What Antigravity knows about the VM

Like every agent, Antigravity is informed that it is running in a VM and what persists across sessions. hotdesk
injects this as a VM-only rule without modifying any files on the host, leaving your own rules intact.

## Files from the Nix store

Files that are symlinks into the Nix store (for example, when managed by Home Manager) are copied into the VM
under the [same conditions](../claude/settings.md#files-from-the-nix-store) as Claude's. Changes to such a
copy are lost when the session ends. This includes the answers to [trust prompts](trust.md), so Antigravity asks
again in every VM.

To keep changes, let Home Manager write a normal file instead of a symlink:

```nix
programs.antigravity-cli.mutableSettings = true;
```
