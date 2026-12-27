# Settings

Your Claude settings apply inside the VM as well, since most of them control how Claude behaves. hotdesk only
adjusts what does not make sense inside a VM:

- Claude's own command sandbox is disabled, because the VM already provides isolation.
- Host-only commands and environment variables are stripped out.
- Rules referencing files in the home folder are adapted so they also apply to host paths.
- Paging is disabled, for Git and other programs, because Claude cannot scroll interactive pagers.

The host settings file is never modified. When adjustments are needed, the VM receives a copy, so changes made
to settings inside the VM are discarded on exit. If the host replaces the file during a session, the VM may
see the new file without hotdesk's adjustments from that point on.

hotdesk reports which settings it omitted, which hooks it could not inspect, and any sandbox or organization
restrictions that do not apply inside the VM. A hook configured as required stays in place, even if it blocks
Claude inside the VM.

hotdesk never executes anything referenced in Claude's settings on the host, because an agent can edit them.

## Files from the Nix store

Settings, skills, and related files are often symlinks into the Nix store (for example, when managed by Home
Manager). hotdesk copies their targets into the VM. Scripts work if the VM has their interpreter, while
host-compiled binaries do not.

Other symlinks only work if they point to something the VM can see. hotdesk reports the rest instead of
copying their targets, because an agent could otherwise plant a symlink to pull arbitrary host files into the
next VM.

An agent can read any file in the Nix store via symlinks, up to a per-startup size limit. While the Nix store
is world-readable on the host, it may still contain sensitive data if misused.

## What is not checked

hotdesk does not inspect project-level settings, plugins, or MCP servers. If an MCP server depends on a program
only installed on the host, it will fail to start without a warning from hotdesk.
