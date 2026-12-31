# State

An agent's state is everything it persists across sessions: logins, conversation history, trusted projects,
and similar data.

By default, the agent in the VM shares its state folder with the agent on the host, so you can resume a
conversation on either side. The trade-off is that an agent in a VM can modify files—such as skills and
hooks—that the host agent loads later.

To keep VM sessions isolated from the host, give a [profile](../configuration/profiles.md) a VM-only state:

```toml
[profiles.claude-open-source]
inherits = "claude"
state = ":repo"
```

## Choosing a state

| `state`        | Shared by                                                                      |
| -------------- | ------------------------------------------------------------------------------ |
| `"~/folder"`   | All sessions using this folder, plus the host agent if it uses the same folder |
| `":ephemeral"` | Nothing—everything is discarded when the VM exits, including conversations     |
| `":worktree"`  | Sessions in the same worktree                                                  |
| `":repo"`      | All worktrees of the repository, or a single project without Git               |
| `":profile"`   | All projects using this profile                                                |
| `":global"`    | All projects and profiles using `:global`                                      |

These keys follow the same scoping rules as [caches](../storage/caches/sharing.md). Unknown keys fail with an
error.

Profiles set to `:worktree`, `:repo`, or `:global` share state with one another—useful when profiles differ
only in the agent version or an environment variable. Different agents never share state.

Because logins live in the state, profiles using different accounts need separate states, either via
`:profile` or a dedicated folder:

```toml
[profiles.claude-work]
inherits = "claude"
state = ":profile"
```

Profiles inherit `state` like other settings. When it is unset everywhere, the agent uses its default folder.
A profile that inherits `:profile` still gets its own separate state.

## Where it is stored

hotdesk stores VM-only states under `~/.local/state/hotdesk` on the host. Each VM only sees its own state, and
the host agent never uses them. Unlike [caches](../storage/overview.md), these are ordinary folders, so writes
are saved immediately: a crash does not lose conversations, and concurrent sessions see each other's changes.

Each state lives in a folder named `v1-HASH` (for example, `~/.local/state/hotdesk/states/v1-4a7c…e21b/`),
where `HASH` is the SHA3-256 hash of the agent and the state's scope: a project, worktree, profile, or
`:global`. For a repository, the scope is its main worktree.

hotdesk also stores the full path or scope name alongside the state, where the VM cannot see it, and checks it
on every startup. If it does not match—or if hotdesk does not recognise the state version—the session refuses
to start. The existing state is left untouched and is never replaced with a fresh one.

Concurrent sessions sharing a state can overwrite each other's changes, just as with a shared host folder
([Claude Code](claude/overview.md#limits), [Antigravity](antigravity/overview.md#limits)).

## Login

You have to sign in once for each new state: once per repository with `:repo`, and in every session with
`:ephemeral`.

If that is too frequent, use `:profile` or `:global`, or provide a token through the profile's
[environment variables](../configuration/profiles.md#separate-accounts).

## Settings from the host

Your settings, skills, commands, and similar files still apply with VM-only state. hotdesk copies them from
the agent's default host folder on every startup. The agent can edit these copies, but its changes are
discarded when the VM exits and never reach the host.

Two kinds of files work differently so the agent can keep its own changes:

- **[Global instructions](instructions.md)** (such as `CLAUDE.md`): your instructions apply in every session,
  and the agent also gets a separate persistent file in its state for its own notes.
- **Claude's `.claude.json` and Antigravity's settings file:** these mix your preferences with agent-managed
  data. hotdesk copies only your preferences, and only when creating a new state. Later edits on the host do
  not update existing states.

### What is not copied

hotdesk never copies logins, conversations, installed plugins, MCP servers, or trusted projects.

Claude's settings can also contain credentials. hotdesk omits anything that is—or could be—a credential, and
reports what it removed:

- **Variables in `env`**, except those hotdesk knows to be safe. If the agent needs another variable, set it
  in the [profile](../configuration/profiles.md).
- **Commands that output credentials.**
- **Headers** on hooks and plugin marketplaces.
- **URLs containing credentials.**

hotdesk cannot detect credentials embedded inside a script, a command, a permission rule, or your
instructions; those are copied as-is.

## Deleting

Unlike a cache, a lost conversation cannot be recreated. hotdesk therefore never deletes a state
automatically, even after its project or worktree is gone. [`hotdesk storage`](../storage/cleanup.md) shows
how much space states use, but never deletes them.

```sh
hotdesk state                               # list states, their projects, and sizes
hotdesk state delete                        # delete states for the current project
hotdesk state delete --project ~/old        # delete states for another project
hotdesk state delete --profile claude-work  # delete a profile's state
hotdesk state delete --key :global          # delete the global state
hotdesk state delete --dry-run              # only show what would be deleted
```

hotdesk shows what will be deleted and asks for confirmation first. You cannot delete a state while a session
is using it.

## Limits

- A state is tied to its project's path. Moving a project starts a new state; with `:worktree`, running
  `git init` in a non-Git project does the same. The old state remains listed until you delete it.
- An agent can read and modify everything in its state. With `:profile` or `:global`, that includes
  conversations from other projects, even across different
  [project groups](../configuration/project-groups.md).
- Conversations stored in a VM-only state cannot be resumed on the host.
- A Claude plugin installed during a session will be disabled in the next one, because Claude tracks enabled
  plugins in its settings file, which hotdesk recopies from the host on startup. To keep it enabled, add it to
  `enabledPlugins` in your host Claude settings.
- If two sessions share a state, an agent in one of them can replace a folder of it with a link just while the other VM
  starts. A copy of your own settings can then end up in another place of that VM, but never outside of it.

## Later

- Moving a state to another project
