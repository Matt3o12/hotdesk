# Project groups

Project groups limit a [profile](profiles.md) to certain projects, so that nobody uses a private account for
work by accident. Without them, every profile starts everywhere.

```toml
[project-groups]
work = ["~/Development/work"]
personal = ["~/Development/personal", "~/notes"]

[profiles.claude-private]
inherits = "claude"
allowed-in = ["personal"]

[profiles.claude-work]
inherits = "claude"
allowed-in = ["work"]
ask-in = ["personal"]
```

A group lists folders, and every project in them belongs to it. If a folder of one group is in a folder of
another, the inner one wins.

A profile starts in the groups of `allowed-in`. In those of `ask-in`, hotdesk asks each time whether to start
it anyway. Everywhere else, it is refused. A profile that names neither is not limited. Each of the two
settings is inherited by itself. A [shell](../cli/shell.md) with a profile has the same limits.

## Projects without a group

If a project is in no group, hotdesk asks once which one it belongs to and remembers the answer. It shows the
folders that the answer counts for. Without a terminal, it refuses to start.

An answer belongs to a path. Another project that is moved there later gets the same answer. No VM can see or
change the answers, and [freeing space](../storage/cleanup.md) does not delete them.

### Changing an answer

```sh
hotdesk projects                          # the groups, their folders and the answers
hotdesk projects set work                 # for the current project
hotdesk projects set work ~/other-folder  # for another one
hotdesk projects forget                   # ask again
hotdesk projects cleanup --dry            # show answers for folders that no longer exist
hotdesk projects cleanup --force          # remove them
```

These commands cannot change what the configuration says.

## What counts

A profile has to be allowed in every folder that the session can reach:

- **The project** counts with all worktrees of its repository, and with folders of other groups inside it.
- **Mounted folders** count, and so does the folder of a dev shell. If such a folder is in a group of
  `ask-in`, hotdesk accepts it without a question, because work may use a public repository as a reference.
- **Other worktrees of a mounted folder** only count if their group is known. The VM gets their commits but
  not their files. For a dev shell, they do not count.

A private profile should therefore never have a client's group in `ask-in`. The private account could
otherwise see a mounted folder of the client without a question. A folder that is only a reference should be
mounted read-only, so that nothing from work is written into it.

## If something is not clear

Mistakes never allow more. A profile that names an unknown group is an error. A profile with limits also does
not start if a folder of the configuration is in two groups, does not exist, or is found through a link that
an agent can change, or if the answers cannot be read.

## Limits

This protects against mistakes of the user, not against somebody who changes the configuration.

hotdesk finds the worktrees of a repository through files that an agent can change, so an agent can hide one
of them. The folder in which the session starts is always checked.

Caches with a [shared key](../storage/caches/sharing.md) are not checked. Projects of different groups that
use the same key share the files in them.
