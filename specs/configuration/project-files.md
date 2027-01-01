# Project files

A project can include its own hotdesk configuration so everyone working on it—and every worktree—gets the same
caches, extensions, and VM size:

```toml
# hotdesk.toml
memory = "8G"

[cargo]
enable = true
```

There are two files, both directly in the project's root folder:

| File                 | Purpose                                                           | Override variable        |
| -------------------- | ----------------------------------------------------------------- | ------------------------ |
| `hotdesk.toml`       | Shared project settings. Commit this to Git                       | `HOTDESK_PROJECT_CONFIG` |
| `hotdesk.local.toml` | Personal overrides. Add it to `.gitignore`; takes higher priority | `HOTDESK_LOCAL_CONFIG`   |

Both files accept every configuration setting except [profiles](profiles.md), [project
groups](project-groups.md), [editor settings](../vm/editor.md#choosing-the-editor),
[`image-updates`](../updates.md#the-system-of-the-vms),
[`return-memory`](../vm/overview.md#giving-memory-back), and [`default-profile`](profiles.md#the-default-profile). Neither file has to exist.
Either can be a symlink (for example, pointing into the Nix store), as long as its target is a regular file of
reasonable size. Relative paths inside a symlinked file are resolved from the folder containing the symlink,
not its target.

## Placing files elsewhere

You can point hotdesk to project files stored outside the repository using environment variables—for example,
in a project's `.envrc`:

```sh
export HOTDESK_PROJECT_CONFIG=~/code/my-project.hotdesk.toml
```

This is useful when you cannot or prefer not to add files to a repository, or when you want personal overrides
shared across all worktrees. On its own, `hotdesk.local.toml` only applies to the worktree that contains it,
since Git does not copy ignored files into new worktrees.

When `HOTDESK_PROJECT_CONFIG` is set, hotdesk ignores both `hotdesk.toml` and `hotdesk.local.toml` inside the
project; `HOTDESK_LOCAL_CONFIG` still applies on top of it. Any file named by these variables must exist, and
relative paths are resolved from the current working directory.

## Accepting the files

An agent can edit files inside the project, and a repository from someone else can contain anything. hotdesk
therefore never applies project files—no matter where they are loaded from—until you accept their settings.
When you start a session, it shows the settings (or what changed since you last accepted them) and asks for
confirmation:

```
hotdesk: the configuration of ~/code/shop/main has changed since you accepted it 12 days ago
(hotdesk.toml, hotdesk.local.toml):

    [mounts]
  + notes = "~/code/shop/notes"

With this change, the VM gets access to more:
  new  ~/code/shop/notes  can be read and changed

Use this configuration? [y/N]
```

If hotdesk has no saved answer for the folder, the prompt says that the folder is new to hotdesk. Seeing that
message for a folder you have already used with hotdesk is a warning sign; see [Limits](#limits).

### What the prompt shows

**The settings** are rendered by hotdesk itself in a fixed order, with full paths (using `~` for your home
folder). Raw file text is never printed, so comments cannot mislead you, and hidden or control characters that
could obscure or reorder text are made visible.

**The access summary** lists what host access the VM gains or loses compared to your previously accepted
settings. Every setting that exposes something outside the VM—or makes hotdesk ask you less often—gets a line.
Your global file and profile are included on both sides, so the summary also shows access that returns when a
project file removes an override. Wildcard patterns that forward multiple environment variables are marked in
uppercase. Newly added access appears last, right above the prompt. If access does not change, the summary says
so explicitly. Mounting a folder inside the project itself is omitted, since the VM already has write access to
the project.

**External dev shells**—a [dev shell](../dev-shells/overview.md) loaded from a flake outside the project—get a
line in the summary. The VM that prepares it receives more than just the flake file: it gets every Git-tracked
file in the enclosing repository (or every file in the selected commit). Outside a Git repository, it gets the
entire folder named by the setting, even if `?dir=` points to a subdirectory. Switching to
[another version](../dev-shells/versions.md) of an external flake appears as a new line, because a different
commit may contain files not present in the working folder. A [remote flake](../dev-shells/remote.md) appears
with its address. You accept the address, not a commit: a later `--refresh-dev-shell` brings in a newer commit
without asking again, unless the address names one. The project's own flake never appears in the
summary, regardless of version.

**Built-in profiles** are covered automatically because your acceptance applies to every profile. The summary
therefore also lists access that only sessions with the built-in `claude` or `antigravity` profiles would
receive—regardless of which profile you are starting—and labels those lines with the profile name. If a mistake
in your global file keeps one of those profiles from loading, a line notes that its access cannot be determined
and explains why.

**Agent-routing and credential variables** can redirect an agent's conversations or login to another party: API
or gateway URLs, logins, cloud provider settings, and trusted certificates. These always appear in the summary,
even when the project sets them to a plain literal value. For a URL, the line shows only the server hostname
rather than the rest of the URL—unless different programs could parse the URL in conflicting ways, in which
case the full value is shown. When such a variable is removed, a line notes that the agent can use its usual
server or login again.

**Global and profile values** are never printed in the prompt. If removing a project setting exposes one of
those values again, the summary names where it comes from without showing the value itself.

### Declining and errors

If you decline, no session starts, and hotdesk explains how to proceed: edit the project file, or disable the
setting in `hotdesk.local.toml`. It never silently falls back to older settings or skips a file. Anything typed
before the prompt appears is discarded so it cannot accidentally confirm it.

Syntax errors and unknown settings are reported before the prompt. Nothing in a project file can format an
error to look like another hotdesk message. All other checks run after you accept, because they depend on the
active configuration—for example, checking that a mounted folder exists or prompting about
[project groups](project-groups.md).

### Without a terminal

If no interactive terminal is attached, hotdesk refuses to start and explains your options. Scripts and CI can
accept project files on the command line:

```sh
hotdesk --accept-project-files claude
```

This applies only to that single session and is not saved. An agent inside a VM cannot pass command-line
options to hotdesk on the host.

### Projects without files

If a project has no project files—or its files set nothing—there is nothing to confirm. On the first start,
hotdesk prints a notice and remembers it:

```
hotdesk: ~/code/shop/feature1 is new to hotdesk and has no project files. Only your global configuration applies.
```

### Other commands

`hotdesk config` and [`hotdesk doctor`](../cli/doctor.md) show the settings from project files and whether you
have accepted them, without prompting or saving an answer. They may check whether paths named in project files
exist even before acceptance, but never display their contents.

Changing a project file never affects a session that is already running. An agent can therefore propose
configuration changes by editing a file, and you decide whether to accept them at the next start.

## When hotdesk asks

hotdesk merges the two project files on their own (excluding your global file and profile) and compares the
result against your last accepted answer for the current folder. It prompts whenever they differ:

- **Values are compared as written.** Changing `"8G"` to `"8192M"` triggers a prompt. Comments, setting order,
  and which of the two files defines a setting do not matter.
- **Disabled is not the same as missing.** A disabled entry stays in the comparison as `false`, because
  removing it could let the global file allow the same thing again. An agent therefore cannot delete
  `hotdesk.local.toml` to regain access you turned off there.
- **Host paths are expanded; VM paths are not.** Host paths are resolved to full paths without following
  symlinks. Paths inside the VM are compared as written.
- **[Dev shells](../dev-shells/overview.md) are normalized.** hotdesk compares dev shells in the canonical form
  it displays—with the full path to the flake folder and its version and name in a fixed order. Thus `ci` and
  `#ci` match, whereas `?ref=v1` and `?ref=refs/tags/v1` count as different even if they lead to the same
  commit.
- **Only your last answer counts.** An agent cannot bring back access you have since removed for a folder, not
  even by altering Git metadata so the folder looks like another repository or a standalone folder. The answer
  belongs to the folder regardless of Git metadata. If hotdesk cannot save a new answer that replaces an older
  one, no session starts.
- **A folder with an answer never silently becomes part of another project.** That could otherwise happen if an
  agent deletes `.git` inside a worktree nested under its main worktree, or if you turn a parent folder into a
  Git repository. No session starts in that folder, even with `--accept-project-files`. Restore `.git`, or run
  `hotdesk projects forget` there to make it part of the enclosing project (this clears only that folder's
  answers).

Each worktree has its own answer, because one worktree may need extra access (such as Docker) that others do
not. If a worktree has no answer yet, hotdesk looks for another existing worktree of the same repository with
identical settings, treating paths inside that worktree as the corresponding paths in this one. If one matches,
hotdesk reuses its answer, prints a notice, and includes the access summary if it is not empty:

```
hotdesk: using the configuration that you accepted in ~/code/shop/feature1 12 days ago
```

If Git's worktree list is damaged or unreasonably long, hotdesk prompts you instead.

## How answers are stored

Anyone able to alter saved answers could grant the next VM extra access to your computer. These safeguards
protect them:

- **Location:** Answers live in `~/.local/state/hotdesk/accepted/` on the host, readable and writable only by
  your user. No VM can access hotdesk's own folders, except for the single [state folder](../agents/state.md)
  used by its agent.
- **Filename:** Each project folder—including each worktree—has its own file, [named](../storage/names.md)
  after the folder's path. hotdesk opens it directly on startup without scanning the directory.
- **Contents:** Each file stores the accepted settings and the repository the folder belonged to when you
  accepted them. hotdesk uses the stored settings only for comparison and showing diffs; a session always loads
  its configuration from the project files themselves. A damaged or unreadable answer file is treated as
  missing.
- **Inheriting from another worktree:** Only when a folder has no saved answer does hotdesk inspect the
  worktrees Git lists. Another worktree's answer qualifies only if it belongs to the same repository both now
  and when you accepted its settings, and a worktree counts as part of a repository only when both sides point
  to each other.
- **No gap between review and use:** hotdesk reads the project files once and runs the session with the exact
  settings it showed you.
- **Concurrent starts:** Starting several sessions at once can never restore an older answer or one you are
  currently deleting.
- **Only your confirmation saves settings:** Without your yes, hotdesk only records that a folder has no
  project files, or saves an answer inherited from another worktree.

For example, suppose a repository has worktrees `main` (the main worktree), `feature1`, and `feature2`, all
with the same `hotdesk.toml`. If you have only used hotdesk in `feature1` so far and accepted its settings,
hotdesk stores this in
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

`accepted` is a Unix timestamp in seconds, and `repository` is the path of the main worktree (or the folder
itself without Git). When you later start hotdesk in `feature2`, there is no file for it yet. hotdesk checks
Git's list of worktrees, finds `feature1`'s file by path, and writes the same answer to a new file for
`feature2`.

If the repository path cannot be represented as text, `repository` is omitted from the file and no other
worktree inherits the answer.

`hotdesk projects forget` deletes the saved answers for all worktrees of the repository so hotdesk prompts
again. If a worktree's `.git` is damaged, run it in that worktree as well, since hotdesk may not be able to
tell which repository it belongs to. [`hotdesk storage cleanup`](../storage/cleanup.md#cleaning-up) also
removes answers for folders that no longer exist. Only these two commands and `hotdesk doctor` read all stored
answers.

These protections guard against VMs. Any program running directly on the host as your user—including an agent
running outside hotdesk—can edit saved answers, just like your global configuration file.

## Limits

- **Disable forbidden access in the global file, not in project files.** Project files are for granting access.
  A restriction in a project file only holds while hotdesk resolves the same folder as the project root, and an
  agent can sometimes change that:
  - If you start hotdesk in a subfolder, an agent can delete the project's `.git` or create a new `.git` inside
    that subfolder. The subfolder then looks like its own new project, so the parent project's files no longer
    apply.
  - A worktree or submodule inside a larger project has no saved answer if no session was ever started in it, or
    only with `--accept-project-files`. If an agent deletes its `.git` and hides that from Git, it becomes part of
    the larger project. The same happens to an unrelated repository inside the project, even if the agent hides
    nothing, and to a submodule while Git cannot read `.gitmodules`, for example during a merge conflict.
  - If a VM can write to the folder containing a project, an agent can rename the project or create another
    folder next to it.

  hotdesk only announces that a folder is new (or whose answer it inherited) on the first start there, and
  suppresses that message under `--accept-project-files`. Whenever the project root is above your current
  folder, hotdesk names it on every start. A folder treated as new gets whatever your global file allows, or an
  inherited answer from another worktree with matching settings.

- If stored answers are damaged, their folders appear new to hotdesk again.
- An agent can create a new worktree with the settings of another worktree—including one you have not used in a
  long time—and the new worktree will inherit that answer, showing the reuse notice above. An agent whose VM
  can write to two repositories can do the same across them.
- The access summary only covers the profile you start and the built-in `claude` and `antigravity` profiles.
  Another custom profile of your own can receive different access from the same settings.
- You accept the settings themselves, not the contents of files they name, nor where branches, tags, and
  symlinks in paths point later. The rules for [`[files]`](../host-configuration/files.md#links) and
  [mounted folders](../vm/mounts.md) still apply.
- A newer version of hotdesk may expand what an already-accepted setting does without prompting you again.
- Switching frequently between branches with different settings in one worktree causes hotdesk to prompt each
  time. Separate worktrees avoid this.
- Do not write secrets into project files. The agent can read them, they appear in the confirmation prompt, and
  they are saved with the answer. Reference a [file that contains the secret](../host-configuration/variables.md)
  instead.
- Saved answers are tied to the project's path. Moving a project triggers a new prompt, and a new worktree
  created at the path of a deleted one can still inherit its old answer.
