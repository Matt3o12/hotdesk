# Project groups

Project groups restrict a [profile](profiles.md) to specific sets of projects so accounts are only used where
they belong—for example, keeping a work or client account out of personal code, and vice versa. Without project
groups, every profile can start anywhere.

```toml
[project-groups]
work = ["~/code/work"]
personal = ["~/code/personal", "~/notes"]

[profiles.claude-private]
inherits = "claude"
allowed-in = ["personal"]

[profiles.claude-work]
inherits = "claude"
allowed-in = ["work"]
ask-in = ["personal"]
```

Each group lists one or more folders; every project under those folders belongs to that group. When one group's
folder is nested inside another's, the more specific (inner) folder wins.

A profile starts freely in its `allowed-in` groups, prompts for confirmation each time in its `ask-in` groups,
and is refused everywhere else. A profile that sets neither is unrestricted. `allowed-in` and `ask-in` are
inherited independently. A [`hotdesk shell`](../cli/shell.md) started with `--profile` enforces the same rules.

## Projects without a group

When a restricted profile is started in a project that does not belong to any group, hotdesk prompts once to
assign it to a group and remembers the choice, showing which folders the assignment covers. If no interactive
terminal is attached, startup is refused.

Saved assignments are keyed by path, so moving a different project to the same path inherits the old
assignment. VMs cannot read or modify saved assignments.

### Changing an answer

```sh
hotdesk projects                          # list groups, their folders, and saved assignments
hotdesk projects set work                 # assign the current project
hotdesk projects set work ~/other-folder  # assign another folder
hotdesk projects forget                   # clear the saved assignment and prompt again next time
hotdesk projects forget --dry-run         # only show which answers would be cleared
```

`forget` also applies to [accepted project files](project-files.md#how-answers-are-stored). Saved answers for
missing folders stay until you remove them with [`hotdesk storage cleanup`](../storage/cleanup.md#cleaning-up).

These commands only manage saved answers; they cannot override rules defined in the configuration file.

## What counts

A profile must be allowed in every folder the session can access:

- **The project**, including all worktrees of its repository and any nested folders belonging to other groups.
- **Mounted folders** and the dev shell's folder. If one of these belongs to an `ask-in` group, hotdesk allows
  it without prompting, since mounted folders are commonly used as references.
- **Other worktrees of a mounted folder**, if their group is known (the VM can read their commits, though not
  their working trees). Other worktrees of a dev shell folder do not count, nor do
  [remote flakes](../dev-shells/remote.md), which have no host folder.

Do not place a group in `ask-in` if the profile must never see its files, because a mounted folder from that
group will be accepted without a prompt. Mount reference folders read-only so nothing from the current project
can be written back into them.

## If something is not clear

Ambiguities fail closed. Naming an unknown group in a profile is an error. A restricted profile also refuses to
start if a configured folder belongs to two groups, does not exist, is reached through a symlink an agent can
modify, or if saved assignments cannot be read.

## Limits

Project groups guard against user mistakes, not against someone who edits the configuration.

Because hotdesk discovers a repository's worktrees from Git metadata that an agent can modify, an agent could
hide a worktree from this check. The folder where the session starts is always checked.

Caches with a [shared key](../storage/caches/sharing.md) are not checked against project groups. Projects in
different groups that use the same cache key share those cached files.
