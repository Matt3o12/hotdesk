# Settings

The user's settings for Claude also apply in the VM, because most of them describe how Claude should behave.
hotdesk only changes what does not fit there:

- Claude's own sandbox for commands is off, because the VM replaces it.
- Commands and variables that only make sense on the host are left out.
- Rules for files in the home folder also apply to the paths of the host.
- Git shows its output without a pager, because Claude cannot scroll.

The file on the host stays as it is. If hotdesk has to adapt it, the VM gets a copy, and changes to the
settings in the VM are lost. If the host replaces the file during a session, the VM may see the original from
then on.

hotdesk says which settings it leaves out, which hooks it cannot check, and whether limits of the sandbox or
of an organization do not apply. A hook that must not fail stays in place, even if it blocks Claude in the VM.

hotdesk never runs on the host what the settings name, because an agent can change them.

## Files from the Nix store

Settings, skills and other files are often links into the Nix store, for example with Home Manager. The VM
gets copies of them. Scripts work if the VM has their interpreter, but other programs do not.

Links to other places do not work, and hotdesk names them. An agent can create links, and could otherwise get
any file of the user into the next VM.

An agent can read everything in the Nix store in this way, up to a limit for each start. The store is readable
for every user of the host, but may still contain private things.

## What is not checked

hotdesk does not look at the settings of a project, plugins and MCP servers. If an MCP server needs a program
that only the host has, it does not start, and hotdesk does not mention it.
