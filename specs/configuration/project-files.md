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
exist. A file can be a symlink, for example into the Nix store. Relative paths in it start at the folder of the link. Its
target has to be an ordinary file of moderate size.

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
hotdesk: the configuration of ~/code/shop/main has changed since you accepted it 12 days ago
(hotdesk.toml, hotdesk.local.toml):

    [mounts]
  + notes = "~/code/shop/notes"

With this change, the VM gets access to more:
  new  ~/code/shop/notes  can be read and changed

Use this configuration? [y/N]
```

For a folder without an answer, the question says that it is new to hotdesk. If you have already used this folder with
hotdesk, that is a warning sign, see [limits](#limits).

**The settings** are written by hotdesk itself, in a fixed order and with complete paths, where `~` is your home folder. The
text of the files is not shown, so comments cannot mislead you. Characters that could hide or rearrange text are made
visible.

**The list of access** says what the VM gets with the new settings and did not get with the accepted ones, and the other way
round. Your global file and the profile count in both, so the list also shows what a removed line makes possible. Every
setting that gives a VM something outside of it, or that makes hotdesk ask you less often, has a line there. Patterns that
pass on many variables are marked in capital letters. New lines come last, directly above the question. If there is nothing,
the list says so. A mounted folder inside the project is not in the list, because the VM can change it anyway.

A [dev shell](../dev-shells/overview.md) from a flake outside the project has a line. The VM that prepares it gets more than
the flake: all files that Git tracks in the repository around it, or all files of the chosen commit. Without Git, it gets the
whole folder that the setting names, even if `?dir=` leads to a folder further down. [Another version](../dev-shells/versions.md)
of this flake is a new line, because a commit can contain files that are not in the folder. The project's own flake has none,
whatever its version.

Your answer counts for every profile. The list therefore also has what only sessions with the built-in profiles `claude` and
`antigravity` would get, whatever you start, and names the profile in these lines. If a mistake in the global file keeps such a
profile from starting, a line says that it is unknown what its sessions get, and why.

Some variables can lead the conversations and the login of the agent to somebody else: the address of its API or of a
gateway, a login, a cloud provider, and the certificates that it trusts. They have a line even if the project only sets a plain
value. For an address, the line names the server, without the rest of the URL. If programs could read the address in different
ways, the line shows all of it. When such a variable is gone, a line says that the agent can use its usual server or login again.

A value that the global file or the profile sets is not in the question. If a session gets it only because a project setting is
gone, its line names where the value comes from, but not the value itself.

If you decline, no session starts, and hotdesk says how to go on: change the file, or switch a setting off in
`hotdesk.local.toml`. It never uses older settings or leaves a file out instead. What you typed before the question does
not count as an answer.

Mistakes in the syntax and unknown settings are reported before the question. Nothing in the files can make such a report look
like another message of hotdesk. Everything else comes after the question, because it depends on the settings: for example a
mounted folder that does not exist, or the question about [project groups](project-groups.md).

### Without a terminal

If hotdesk cannot ask, no session starts, and the error says what you can do. A script or CI can accept the settings on the
command line:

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
not ask or accept anything. They also look at the files and folders that the project files name, for example whether they
exist, even if you have not accepted that yet. They do not show what is in them.

A change never affects a session that already runs. An agent may therefore suggest a setting by editing a file, and you
decide at the next start.

## When hotdesk asks

hotdesk merges the two files, without the global file and the profile, and compares the result with your last answer for
this folder. It asks if they differ:

- **Values** are compared as they are written, so `"8192M"` instead of `"8G"` is a change. Comments, the order of settings, and
  which of the two files a setting is in do not count.
- **Switched off is not the same as missing.** An entry that is switched off stays in the result as `false`, because without
  it, the global file may allow the same thing. An agent can therefore not delete `hotdesk.local.toml` to get back access that
  this file switches off.
- **Paths on the host** are made complete, but links in them are not followed. Paths in the VM stay as written.
- **A [dev shell](../dev-shells/overview.md)** is compared in the form in which hotdesk shows it: with the complete path of its
  folder, and its version and name in a fixed order. `ci` and `#ci` are therefore the same, but `?ref=v1` and
  `?ref=refs/tags/v1` are different, even if they lead to the same commit.
- **Only the last answer counts.** An agent cannot bring back access that you have since removed for this folder, not even by
  changing Git's files so that it seems to belong to another repository, or to none. The answer belongs to the folder,
  whatever Git says. If hotdesk cannot store a new answer that replaces an older one, no session starts.
- **A folder with an answer does not silently become a part of another project.** That would happen if an agent deletes the
  `.git` of a worktree inside its main worktree, or if you turn a folder above it into a repository. No session starts in such
  a folder then, not even with `--accept-project-files`. Restore the `.git`, or run `hotdesk projects forget` there to make it a
  part of the outer project. This only deletes the answers for that folder.

Each worktree has its own answer, because one may need more than the others, for example Docker. If a worktree has none,
hotdesk takes over the answer of another existing worktree of the repository with the same settings. A path inside the other
worktree then counts as the same path in this one. hotdesk tells you about it, and adds the list of access if it is not empty:

```
hotdesk: using the configuration that you accepted in ~/code/shop/feature1 12 days ago
```

If Git's list of worktrees is damaged or unreasonably long, hotdesk asks you instead.

## How answers are stored

Whoever can change a stored answer can give the next VM access to this computer. These rules protect them:

- **Place:** answers are in `~/.local/state/hotdesk/accepted/` on the host, and only your user can read or change them. No
  VM sees hotdesk's own folders, except for the one [state](../agents/state.md) that its agent uses.
- **Name:** each folder of a project has a file of its own, [named](../storage/names.md) after the path of this folder. A
  worktree is such a folder, too. hotdesk opens this file directly and never searches for it at a start.
- **Content:** the accepted settings, and the repository to which the folder belonged at that time. hotdesk uses the settings
  only to compare and to show what has changed. A session always gets its settings from the files themselves. A damaged or
  unreadable answer counts as none.
- **Taking over an answer:** only for a folder without an answer does hotdesk look at the files of the worktrees that Git
  lists. The other folder has to belong to the same repository now, and also when you accepted its settings. A worktree only
  counts as part of a repository if both refer to each other.
- **No gap between question and use:** hotdesk reads the files once, and uses exactly what it has shown to you.
- **Several starts at once** never bring back an older answer, or one that you are deleting at that moment.
- **Only your yes stores settings:** without it, hotdesk only stores that a folder has no project files, or an answer that it
  takes over from another worktree.

For example, a repository has the worktrees `main`, `feature1` and `feature2`, all with the same `hotdesk.toml`. `main` is
the main worktree. You have only used hotdesk in `feature1` so far, and accepted the settings there. This is then in
`~/.local/state/hotdesk/accepted/v1-1fc4a7d3b3052b94205a7c16e20713d54d75dedbd73262d439eabfbce7eafea0.json`:

```json
{
  "version": 1,
  "folder": "/Users/you/code/shop/feature1",
  "repository": "/Users/you/code/shop/main",
  "accepted": 1798476000,
  "settings": {
    "memory": "8G",
    "mounts": { "notes": "/Users/you/code/shop/notes" }
  }
}
```

`accepted` is the time in seconds since 1970, and `repository` is the path of the main worktree, or the folder itself without
Git. If you now start hotdesk in `feature2`, there is no file for it yet. hotdesk goes through Git's list of worktrees, finds
the file for `feature1` by its path, and stores the same answer in a new file for `feature2`.

If the path of the repository cannot be written as text, it is missing in the file, and no other worktree takes over the
answer.

`hotdesk projects forget` deletes the answers of all worktrees of the repository, so that hotdesk asks again. If the `.git` of a
worktree is damaged, run it in that worktree as well, because hotdesk may not know then to which repository it belongs.
`hotdesk projects cleanup` also covers answers for folders that no longer exist. Only these commands and `hotdesk doctor`
read all answers.

The protection is against VMs. A program that runs directly on the host as your user, including an agent without hotdesk,
can change the answers, just like the global file.

## Limits

- **Switch off in the global file what must never reach a VM.** Project files are for giving access. A switch in them only
  holds as long as hotdesk uses the same folder as the project, and an agent can sometimes change that:
  - If you start hotdesk in a subfolder, an agent can delete the project's `.git`, or create one in the subfolder. The
    subfolder is then a project of its own. It is new to hotdesk, so the project files above it no longer apply.
  - If you have only ever started a worktree with `--accept-project-files`, it has no answer. If it is inside its main
    worktree and an agent deletes its `.git`, it becomes a part of the main worktree.
  - If a VM can write to the folder that contains a project, an agent can rename the project or put another one next to it.

  hotdesk tells you about a new folder only once: at the first start there, it says that the folder is new, or whose answer
  it takes over. With `--accept-project-files`, it does not say that. If the project is a folder above the current one, hotdesk
  names it at every start. A new folder gets what the global file allows, or what you accepted in another worktree with the
  same settings.

- If the stored answers are damaged, their folders are new to hotdesk as well.
- An agent can create a worktree with the settings of another one, also with those of a worktree that you have not used for
  a long time. A new worktree then takes over that answer, with the message above. An agent whose VM can write to two
  repositories can do the same from one to the other.
- The list of access is for the profile that you start and the built-in ones. Another profile of your own can get something
  else with the same settings.
- You accept the settings, not the content of files that they name, nor where branches, tags and links in paths lead. The rules for
  [`[files]`](../host-configuration/files.md#links) and [mounted folders](../vm/mounts.md) still apply.
- A new version of hotdesk can give an accepted setting more effect. It does not ask again then.
- If you often switch between branches with different settings in one worktree, hotdesk asks each time. Separate worktrees
  avoid that.
- Do not write secrets into project files. The agent can read them, they appear in the question, and they are stored with
  the answer. Name a [file that contains the secret](../host-configuration/variables.md) instead.
- Your answers belong to the project's path. After you move it, hotdesk asks again. A new worktree at the path of a
  deleted one can still have its answer.
