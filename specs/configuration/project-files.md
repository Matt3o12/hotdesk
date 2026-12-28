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
| `hotdesk.toml`       | What everybody needs. It belongs in Git                            | `HOTDESK_PROJECT_CONFIG` |
| `hotdesk.local.toml` | What only you need. Add it to `.gitignore`; it has higher priority | `HOTDESK_LOCAL_CONFIG`   |

Both accept every setting except [profiles](profiles.md) and [project groups](project-groups.md). The files do not have to
exist. Symlinks are followed, relative and absolute ones, for example into the Nix store. Relative paths in a file start at the
folder of the link. What it leads to has to be an ordinary file of moderate size.

## Files in another place

The variables name a file to use instead, for example in the project's `.envrc`:

```sh
export HOTDESK_PROJECT_CONFIG=~/code/my-project.hotdesk.toml
```

This fits projects to which you cannot or do not want to add a file, and settings of your own that all worktrees should
share. `hotdesk.local.toml` itself only applies to the worktree that contains it, because Git does not copy ignored
files into a new one.

With `HOTDESK_PROJECT_CONFIG`, hotdesk ignores both files in the project. A file from `HOTDESK_LOCAL_CONFIG` still
applies. A file that a variable names has to exist, and a relative path starts at the current folder.

## Accepting the files

An agent can change files in the project, and a repository from somebody else can contain anything. So hotdesk only uses
project files after you have accepted their settings, wherever the files are. When you start a session, it shows them, or
what has changed since you last accepted them:

```
hotdesk: the configuration of ~/code/shop/main has changed since you accepted it on 28 December
(hotdesk.toml, hotdesk.local.toml):

    [mounts]
  + notes = "~/code/shop/notes"

With this change, the VM gets access to more:
  new  ~/code/shop/notes  can be read and changed

Use this configuration? [y/N]
```

For a project without an answer, the question says that it is new to hotdesk. If you have used the project before, something
is wrong then, see [limits](#limits).

**The settings** are written by hotdesk itself, in a fixed order and with complete paths, where `~` is your home folder. The
text of the files is not shown, so comments cannot mislead you. Characters that could hide or rearrange text are made
visible.

**The list of access** compares what this session would get with the accepted settings and with the new ones, together with
your global file and the profile. It therefore also shows what becomes possible because a line is missing. Every setting
that gives a VM something outside of it, or that makes hotdesk ask you less often, has a line there. Patterns that pass on
many variables stand out. New lines come last, directly above the question. If there is nothing, the list says so.

If you decline, no session starts, and hotdesk says how to go on: change the file, or switch a setting off in
`hotdesk.local.toml`. It never uses older settings or leaves a file out instead. What you typed before the question does
not count as an answer.

Mistakes in the files are reported before the question. Everything else, such as the question about
[project groups](project-groups.md), comes after it, because it depends on the settings.

### Without a terminal

If hotdesk cannot ask, no session starts. A script or CI can accept the settings on the command line:

```sh
hotdesk --accept-project-files claude
```

This only counts for one session and is not remembered. An agent in a VM cannot pass options to hotdesk on the host.

### Projects without files

Without project files, or with files that set nothing, there is nothing to accept. The first time, hotdesk only tells you,
and remembers it:

```
hotdesk: ~/code/shop/feature1 is new to hotdesk and has no project files. Only your global configuration applies.
```

### Other commands

`hotdesk config` and [`hotdesk doctor`](../cli/doctor.md) show what the files say and whether you have accepted it, but do
not ask or accept anything.

A change never affects a session that already runs. An agent may therefore suggest a setting by editing a file, and you
decide at the next start.

## When hotdesk asks

hotdesk merges the two files, without the global file and the profile, and compares the result with your last answer for
this worktree. It asks if they differ:

- **Values** are compared as they are written, so `"8192M"` instead of `"8G"` is a change. Comments, the order of settings, and
  which of the two files a setting is in do not count.
- **Switched off is not the same as missing.** An entry that is switched off stays in the result as `false`, because without
  it, the global file may allow the same thing. An agent can therefore not delete `hotdesk.local.toml` to get back access that
  this file switches off.
- **Paths on the host** are made complete, but links in them are not followed. Paths in the VM stay as written.
- **Only the last answer counts.** An agent cannot bring back access that you have removed in this worktree since.

Each worktree has its own answer, because one may need more than the others, for example Docker. If a worktree has none,
hotdesk takes over the answer of another existing worktree of the repository with the same settings. A path inside the other
worktree then counts as the same path in this one. hotdesk tells you about it, and adds the list of access if it is not empty:

```
hotdesk: using the configuration that you accepted in ~/code/shop/feature1 on 28 December
```

## How answers are stored

Whoever can change a stored answer can give the next VM access to this computer. These rules protect them:

- **Place:** answers are in `~/.local/state/hotdesk/accepted/` on the host, and only your user can read or change them. No
  VM sees hotdesk's own folders, except for the one [state](../agents/state.md) that its agent uses.
- **Name:** there is one file for each repository, [named](../storage/names.md) after its main worktree, or after the
  project without Git.
- **Content:** each worktree has an entry with the accepted settings, also the main worktree. hotdesk uses them only to
  compare and to show what has changed. A session always gets its settings from the files themselves. A damaged or
  unreadable answer counts as none.
- **Assignment:** a worktree only counts as part of a repository if both refer to each other.
- **No gap between question and use:** hotdesk reads the files once, and uses exactly what it has shown to you.
- **Several starts at once** never lose an answer or bring back an older one.
- **Only your yes adds something new:** settings that differ from all stored answers are only stored after it.

For example, a repository has the worktrees `main`, `feature1` and `feature2`, all with the same `hotdesk.toml`. `main` is
the main worktree. You have only used hotdesk in `feature1` so far, and accepted the settings there. This is then in
`~/.local/state/hotdesk/accepted/v1-936f15eb976cef19ec8409e7e19f3bd62fc1b542a596fd621690184e4407c1d8.json`:

```json
{
  "version": 1,
  "repository": "/Users/you/code/shop/main",
  "worktrees": {
    "/Users/you/code/shop/feature1": {
      "accepted": "2026-12-28T17:40:00+01:00",
      "settings": {
        "memory": "8G",
        "mounts": { "notes": "/Users/you/code/shop/notes" }
      }
    }
  }
}
```

`main` has no entry yet. If you now start hotdesk there or in `feature2`, it finds this file by the path of the main
worktree, and takes over the answer.

`hotdesk projects forget` deletes all answers of the repository, so that hotdesk asks again. `hotdesk projects cleanup` also
covers answers for folders that no longer exist.

The protection is against VMs. A program that runs directly on the host as your user, including an agent without hotdesk,
can change the answers, just like the global file.

## Limits

- Use project files to give access, not to take it away. An agent can change Git's files so that a project looks new, and
  delete the project files. There is nothing to ask about then, only the notice for a new project, and only the global file
  applies. Whatever must never reach a VM therefore has to be switched off there.
- An agent can create a worktree with the settings of another one, also with those of a worktree that you have not used for
  a long time. A new worktree then takes over that answer, with the message above. The same is possible with another
  repository to which its VM can write.
- The list of access is for the profile that you start. Another one can get something else with the same settings.
- You accept the settings, not the content of files that they name, nor where links in paths lead. The rules for
  [`[files]`](../host-configuration/files.md#links) and [mounted folders](../vm/mounts.md) still apply.
- A new version of hotdesk can give an accepted setting more effect. It does not ask again then.
- If you often switch between branches with different settings in one worktree, hotdesk asks each time. Separate worktrees
  avoid that.
- Do not write secrets into project files. The agent can read them, they appear in the question, and they are stored with
  the answer. Name a [file that contains the secret](../host-configuration/variables.md) instead.
- Your answers belong to the project's path. After you move it, hotdesk asks again. A new worktree at the path of a
  deleted one can still have its answer.
