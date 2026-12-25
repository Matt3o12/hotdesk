# Host configuration

Agents and tools behave as the user expects only if some of the user's configuration
reaches the VM. Copying everything does not work: files refer to programs that only exist on
the host, contain secrets, or depend on host paths.

## Building blocks

Everything that reaches a VM is described by a few generic rules:

| Rule         | Meaning                                                             |
| ------------ | ------------------------------------------------------------------- |
| **Mount**    | A folder that both sides see live                                   |
| **File**     | Written into the VM at the start, copied from the host or generated |
| **Cover**    | Shown in the VM instead of a file in a mounted folder               |
| **Variable** | An environment variable, passed on or set                           |
| **Cache**    | A folder that only VMs see and that survives them                   |
| **Script**   | Prepares the VM as its administrator, before the agent starts       |

Copied files and covers are independent of the original. Changes in the VM are lost, and the host's
file is never modified. If the host replaces a covered file during a session, the VM may see the
original from then on.

The terminal's colours and the time zone are passed on. The language is not, because the VM only has
a neutral one.

Users can write such rules themselves for tools that hotdesk does not know, except for scripts.

## Named sections

Tools that need more than a plain copy have their own section, such as `[git]`. **A section
only produces rules.** The core applies the rules and does not know Git or any other tool.

- Git and the agents are built in and work without any configuration.
- [Extensions](extensions.md) work in the same way, but have to be switched on, except for Nix. They can also ask for an
  ability of the VM that is usually off.
- Every part of a section can be switched off or replaced, except for the [build cache of Nix](storage.md#nix-builds).
- `hotdesk config` shows whether each part is on, so that it stays clear what the VM receives.

## Git

_Milestone "Mounts"._ hotdesk generates a small Git configuration for the VM instead of
copying the user's. Editors, pagers and diff tools in the original are often host programs.

- **Identity:** name and email, as Git on the host resolves them for the project and for
  every added repository. Different identities for different repositories keep working. If
  there is none, commits fail instead of using an invented one. Repositories inside a mounted one
  use its identity. New ones elsewhere in the VM get the user's global one.
- **Ignore rules:** a copy of the user's global ignore file, so that an agent does not commit
  files that Git hides on the host. Only the user's configuration decides which file that is, not
  the project's, because an agent could make it name any file. If the user keeps this file or
  Git's configuration in a folder that an agent can write to, such as a project with dotfiles, the
  agent decides what the next VM gets a copy of.
- **Safe defaults for a VM:** no commit signing, and Git does not clean up worktrees that it
  cannot see.

An agent can write to a repository's configuration, and Git runs programs that are named there.
hotdesk therefore only uses Git on the host to read settings and the list of files in a repository,
in a way that runs none of them.

Aliases and other preferences are not passed on. A user who wants them can provide a Git
configuration for the VM, which is applied on top.

## Secrets

Anything that reaches the VM can be read by the agent. A rule for a file that contains a token
hands that token to the agent. The exception is a [login](networking.md#logins) that only the proxy on the host uses.

Claude cannot work without a login, so the VM of a [profile](configuration.md#profiles) gets what belongs
to Claude: its state with a stored login, also `~/.claude.json`, which may contain keys, and API keys and
tokens for Claude in the environment. On Linux, the logins of Claude's MCP servers are stored together with its own, so
the VM gets them as well. hotdesk does not hand over other credentials on its own. See
[agent-runtimes](agent-runtimes.md#claude-code).

## Personal layer

_Milestone "Nix modules"._ Generated files cover the basics. Users of Home Manager can go
further and describe their environment in the VM with the modules they already have: shell,
editor, Git with its tools, and Claude's settings.

- **It is built for Linux**, so programs that a configuration refers to exist in the VM.
- **It is a layer on top of the image**, not a new image. The base image stays the same for
  everyone and can be cached, while the layer is small and private.
- **It is read-only and shared** by all VMs, unlike a prepared [dev shell](dev-shells.md), of which
  each VM gets a copy.
- **It replaces the matching built-in sections.** Nothing is copied from the host that the
  layer already provides.
- It only covers the user's environment. System services belong in the image or in an
  [extension](extensions.md).
- Building it needs a Linux builder or a cache, like the image.
