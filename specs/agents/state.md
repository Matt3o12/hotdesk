# State

The state of an agent is what it keeps between sessions: its login, conversations, and answers such as whether you
trust a project. By default, sessions use the same folder as the agent on the host, so you can continue a
conversation on either side. The downside is that an agent in a VM can change files that the agent on the host loads
later, such as skills and hooks.

A [profile](../configuration/profiles.md) can keep its state for VMs only instead:

```toml
[profiles.claude-open-source]
inherits = "claude"
state = ":repo"
```

## Choosing a state

| `state`        | Shared by                                                                  |
| -------------- | -------------------------------------------------------------------------- |
| `"~/folder"`   | All sessions that use this folder, and the agent on the host if it uses it |
| `":ephemeral"` | Nobody. Everything is lost with the VM, including conversations            |
| `":worktree"`  | Sessions in the same worktree                                              |
| `":repo"`      | All worktrees of the repository, or a single project without Git           |
| `":profile"`   | All projects, but only with this profile                                   |
| `":global"`    | All projects and all profiles that use `:global`                           |

The keys `:worktree`, `:repo`, `:profile` and `:global` mean the same as for [caches](../storage/caches/sharing.md). An unknown key with a
colon is an error.

With `:worktree`, `:repo` and `:global`, profiles share a state, for example if they only differ in the version of the
agent or in a variable. Different agents never share one. The login is part of the state, so profiles for different accounts
need `:profile` or a folder of their own:

```toml
[profiles.claude-work]
inherits = "claude"
state = ":profile"
```

Without `state`, a profile uses the setting of the profile that it inherits from, and in the end the usual folder of the
agent. An inherited `:profile` means a state of its own for each of the two profiles.

## Where it is stored

hotdesk keeps these states in `~/.local/state/hotdesk` on the host, and a VM only sees its own. They are ordinary
folders, not [caches](../storage/overview.md): every change is stored at once, so sessions that run at the same time
see each other's conversations, and a crash does not lose them. The agent on the host does not know these folders.

The folder of each state is named `v1-HASH`, for example
`~/.local/state/hotdesk/states/v1-4a7c…e21b/`. `HASH` is the SHA3-256 of the agent and of what the state belongs to: a
project, a worktree, a profile or `:global`. A repository is represented by its main worktree. The full path or name is
stored next to what the VM sees, and has to match. If it does not, or if the version is unknown, hotdesk neither uses nor
deletes the state, and also creates no new one that would hide it.

Sessions that share a state can still overwrite each other's changes, as with a shared folder
([Claude Code](claude/overview.md#limits), [Antigravity](antigravity/overview.md#limits)).

## Login

A new state has no login. You log in once for each state, so with `:repo`, once for each repository. `:ephemeral` asks
in every session.

If that is too often, use `:profile` or `:global`, or give the profile a token in its
[variables](../configuration/profiles.md#separate-accounts).

## Settings from the host

A new state would also have no settings. So your settings, skills, commands and similar files from the agent's usual
folder on the host apply in the VM, too. hotdesk copies them at every start. A session can change its copies, but these
changes are lost with the VM.

Two kinds of files work differently, so that the agent can keep what it changes:

- **Instructions**, such as `CLAUDE.md`: yours from the host always apply, and the agent cannot change them for later
  sessions. The state also has a file of its own, which starts empty. The agent can write there what it should remember,
  and both apply together.
- **Files in which an agent mixes settings with its own data**, which are Claude's `.claude.json` and Antigravity's
  settings file: they belong to the state. A new state starts with your preferences from the host, but without logins,
  answers to trust prompts and data about projects. Later changes on the host do not reach it.

Nothing that a session changes here ever reaches the host. Logins, conversations, installed plugins and answers to trust
prompts are never copied from the host.

Settings that are a login or may contain one are left out, and hotdesk names them. Of the variables in Claude's `env`,
only those stay that hotdesk knows and that never contain a login. If the agent needs another one, set it in the
[profile](../configuration/profiles.md). Commands that print a login, headers of hooks and marketplaces, and addresses with
a login in them are left out as well. MCP servers are not copied either, because they can contain keys.

## Deleting

A conversation cannot be created again like a cache. hotdesk therefore never deletes a state by itself, not even if its
worktree or project is gone, and `hotdesk cache` does not touch it.

```sh
hotdesk state                               # list states, their projects and sizes
hotdesk state delete                        # delete the states of the current project
hotdesk state delete ~/old                  # delete the states of another project
hotdesk state delete --profile claude-work  # delete the state of a profile
hotdesk state delete --key :global          # delete the state that all projects share
```

hotdesk shows what it will delete and asks first. A state that a session uses cannot be deleted.

## Limits

- The state of a project belongs to its path. After you move the project, it starts with a new state, and the old one
  stays in the list.
- An agent can read and change everything in its state. With `:profile` or `:global`, this includes
  conversations about other projects, also those of other
  [project groups](../configuration/project-groups.md).
- Conversations cannot be continued on the host.
- hotdesk does not recognise a login in the middle of a command, a permission rule, a script or an instruction. These are
  copied as they are.
- A project without Git that becomes a repository gets a new state with `:worktree`. The old one stays in the list.
- A plugin that you install in a session stays installed, but is off in the next one, because Claude notes in its settings
  which plugins are on. Turn it on in `enabledPlugins` in the settings on the host.

## Later

- Moving a state to another project
