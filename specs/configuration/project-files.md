# Project files

A project can bring its own hotdesk configuration, so that everybody who works on it, and every worktree, gets the same
caches, extensions and VM size:

```toml
# hotdesk.toml
memory = "8G"

[cargo]
enable = true
```

There are two files, both directly in the project's folder:

| File                 | For                                                                | Replaced by              |
| -------------------- | ------------------------------------------------------------------ | ------------------------ |
| `hotdesk.toml`       | What everybody needs. It belongs into Git                          | `HOTDESK_PROJECT_CONFIG` |
| `hotdesk.local.toml` | What only you need. Add it to `.gitignore`; it has higher priority | `HOTDESK_LOCAL_CONFIG`   |

Both accept every setting except [profiles](profiles.md) and [project groups](project-groups.md). They do not have to
exist.

## Files in another place

The variables name a file to use instead, for example in the project's `.envrc`:

```sh
export HOTDESK_PROJECT_CONFIG=~/code/my-project.hotdesk.toml
```

This fits projects to which you cannot or do not want to add a file, and settings of your own that all worktrees should
share. `hotdesk.local.toml` itself only applies to the worktree that contains it, because Git does not copy ignored
files into a new one.

With `HOTDESK_PROJECT_CONFIG`, hotdesk ignores both files in the project. A file from `HOTDESK_LOCAL_CONFIG` still
applies. A file that a variable names has to exist.

## Accepting a file

An agent can change files in the project, and a repository from somebody else can contain anything. So hotdesk only uses
a project file after you have accepted it, wherever the file is. When you start a session, it shows a new file, or what
has changed since you last accepted it:

```
hotdesk: hotdesk.toml has changed since you accepted it:

    [mounts]
  + notes = "~/notes"

It gives the VM access to more of this computer:
  ~/notes  can be read and changed

Use this configuration? [y/N]
```

hotdesk names everything separately that reaches beyond the project, such as mounted folders, copied files, forwarded
variables, ports, nested VMs and caches that other projects share. If you decline, or if hotdesk cannot ask, no session
starts. hotdesk never uses an older version or leaves the file out instead.

hotdesk [remembers your answer](#how-answers-are-stored) and asks again when:

- **a setting changes.** Comments and formatting do not count.
- **a path leads to another folder than before**, for example a relative path in a worktree in another place.
- **an earlier version comes back.** Only the last one that you accepted counts, so an agent cannot bring back access that
  you have removed.

Each worktree has its own answer, because branches can have different files. A new worktree does not ask if its files are
the same as those that you last accepted in the repository.

Only starting a session asks. `hotdesk config` and [`hotdesk doctor`](../cli/doctor.md) show what the files say and
whether you have accepted them, but do not accept anything.

A change never affects a session that already runs. An agent may therefore suggest a setting by editing the file, and you
decide at the next start.

## How answers are stored

Whoever can change a stored answer can give the next VM access to this computer. These rules protect them:

- **Place:** answers are in `~/.local/state/hotdesk/accepted/` on the host, with one file for each worktree. Only your
  user can read or change them, and no VM can see them. hotdesk refuses to mount this folder or one that contains it. The
  states that agents keep for VMs only are in another folder next to it, and a VM only sees its own.
- **Name:** a file is called `v1-HASH.json`. `HASH` is the SHA3-256 of the worktree's full path without symlinks, because a
  path itself can be too long for a name. The hash protects nothing by itself: the path is also in the file and has to match.
- **Version:** `v1` stands for the hash and the format together, and is also in the file. If either changes, the number
  changes. An answer with an unknown version, or one that does not match its name, counts as none. A new answer replaces
  those of older versions, so that they cannot come back.
- **Content:** hotdesk stores the accepted settings themselves and the folders that their paths led to. It compares all of
  them, and also needs them to show what has changed.
- **Assignment:** an answer belongs to one worktree of one repository. A new worktree only profits from an answer if its
  repository confirms that the two belong together. For that, hotdesk looks for the newest answer of the same repository and
  compares it like the worktree's own. If it matches, the new worktree gets an answer of its own. This confirmation is necessary so that an agent cannot claim the answers of another project by changing
  Git's files.
- **No gap between question and use:** hotdesk reads a file once, and uses exactly what it has shown to you. If an agent in
  another session changes the file while you read, this start is not affected, and the next one asks again.
- **In case of doubt, hotdesk asks:** a missing, damaged or unreadable answer counts as none. hotdesk only stores an
  answer after a clear yes.

For example, after you have accepted the `hotdesk.toml` of the worktree `/Users/you/code/shop/main`, this is in
`~/.local/state/hotdesk/accepted/v1-936f15eb976cef19ec8409e7e19f3bd62fc1b542a596fd621690184e4407c1d8.json`:

```json
{
  "version": 1,
  "repository": "/Users/you/code/shop/.git",
  "worktree": "/Users/you/code/shop/main",
  "accepted": "2026-12-28T17:40:00+01:00",
  "files": [
    {
      "path": "/Users/you/code/shop/main/hotdesk.toml",
      "content": "memory = \"8G\"\n\n[mounts]\nnotes = \"../notes\"\n",
      "leads-to": { "../notes": "/Users/you/code/shop/notes" }
    }
  ]
}
```

If the agent now changes `../notes` to `~/.ssh` in `hotdesk.toml`, the file no longer matches the answer, and the next
start asks. The agent cannot adapt the answer, because the VM only sees the worktree and not `~/.local/state/hotdesk`.

The protection is against VMs. A program that runs directly on the host as your user, including an agent without hotdesk,
can change the answers, just like the global file.

## Limits

- You accept the configuration, not the content of files that it names. If an agent can write to one of these files, it
  can change what the next VM receives, as described for [`[files]`](../host-configuration/files.md#links).
- The agent can read the files in the project. Do not write secrets into them, but name a
  [file that contains the secret](../host-configuration/variables.md).
- Your answers belong to the project's path. After you move it, hotdesk asks again.
