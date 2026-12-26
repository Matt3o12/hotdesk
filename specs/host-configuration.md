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

- **Users can write such rules themselves** for tools that hotdesk does not know, see
  [configuration](configuration.md#a-project). Covers and scripts are only for hotdesk itself.
- **Files and covers never change the original.** What the VM changes in them is lost. If the host replaces a covered
  file during a session, the VM may see the original from then on.
- **The terminal's colours and the time zone are passed on.** The language is not, because the VM only has a neutral one.

## Named sections

Tools that need more than a plain copy have their own section, such as `[git]`. **A section only produces rules.** The
core applies them and does not know Git or any other tool.

Git and the agents are built in and work without any configuration. [Extensions](extensions.md) work in the same way.
`hotdesk config` shows the settings of all sections.

## Git

hotdesk generates a small Git configuration for the VM instead of copying the user's. Editors, pagers and diff tools in
the original are often host programs.

```toml
[git]
copy-ignore = true      # the default
other-worktrees = true  # the default
```

- **Commits carry the user's name and email**, as Git on the host resolves them for the project and for every added
  repository. Different identities for different repositories keep working. Repositories inside a mounted one use its
  identity, and new ones elsewhere in the VM get the user's global one. Without an identity, commits fail instead of
  using an invented one.
- **The VM gets a copy of the user's global ignore file**, so that an agent does not commit files that Git hides on the
  host. `copy-ignore = false` switches this off. Only the user's configuration decides which file that is, not the
  project's, because an agent could make it name any file.
- **This file and Git's configuration should not be in a folder that an agent can write to**, such as a project with
  dotfiles. Otherwise, the agent decides what the next VM gets a copy of.
- **Commits and tags are not signed**, because the key is only on the host.
- **Git in the VM does not forget worktrees that it cannot see.** `other-worktrees` decides whether the agent can read the
  [other worktrees](vm-runtime.md#mounts) of the project.
- **Aliases and other preferences are not passed on.** A user who wants them can [copy a file](configuration.md#files-of-the-host)
  to `~/.gitconfig` in the VM. It has priority over the generated configuration, but cannot switch on signing.

**A repository cannot run programs on the host through hotdesk.** An agent can write to a repository's configuration, and
Git runs programs that are named there. hotdesk therefore only uses Git on the host in ways that run none of them.

## Secrets

**Anything that reaches the VM can be read by the agent.** A rule for a file that contains a token hands that token to
the agent.

Claude cannot work without a login, so the VM of a [profile](configuration.md#profiles) gets the logins and keys that
belong to Claude, see [agent-runtimes](agent-runtimes.md#claude-code). hotdesk does not hand over other credentials on
its own, such as SSH keys.

With the milestone "Network sandbox", the proxy on the host can use a [login](networking.md#logins) for the VM, which
never sees it.

## Later

### Personal layer

Users of Home Manager could describe their environment in the VM with the modules they already have: shell, editor, Git
with its tools, and Claude's settings. The [module](configuration.md#nix-modules) that exists only writes hotdesk's own
configuration.

- **It is built for Linux**, so programs that a configuration refers to exist in the VM. Building it needs a Linux builder
  or a cache, like the image.
- **It is a layer on top of the image**, not a new image. The image stays the same for everyone and can be cached, while
  the layer is small and private. All VMs share it, and none can change it.
- **It replaces the matching built-in sections.** Nothing is copied from the host that the layer already provides.
- **It only covers the user's environment.** System services belong in the image or in an [extension](extensions.md).
