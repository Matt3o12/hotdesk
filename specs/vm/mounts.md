# Mounted folders

A mounted folder is a host folder shared live with the VM—changes on either side appear immediately on the
other. The current project is always mounted, and you can mount additional folders as needed.

Mounted folders appear at the same absolute path inside the VM as on the host, so file paths in error messages
and agent conversation history match on both sides. If the project path traverses a symlink, the VM uses the
resolved real path and hotdesk warns you. Files created by the VM in a mounted folder are owned by the host
user.

## The project

A session starts in the current working directory and mounts the entire Git worktree containing it, with write
access to both the working tree and its Git metadata.

### Other worktrees

hotdesk also mounts the repository's other worktrees read-only so Git does not lose track of them. When Git
cannot see a worktree's folder, it assumes you deleted it. Agents often create a temporary worktree (for
example, `git worktree add /tmp/experiment`) and run `git worktree prune` afterwards—which causes Git to drop
**every worktree it cannot see** unless it is locked. Because the VM works on the same repository, that
affects the host too: the folder stays on disk, but Git no longer recognizes it as a worktree. Your files and
branches remain intact, though anything staged is lost, and commits not on a branch can be lost as well.
`git gc` would do the same to worktrees that have not been used for three months, so hotdesk turns that off in the VM.

As a result, the agent can read everything in your other worktrees, including uncommitted changes and
Git-ignored files such as `.env`. To hide them, set `other-worktrees = false` under
[`[git]`](../host-configuration/git.md). The agent can still see all branches and commits, since they live in the
shared repository.

hotdesk mounts up to 200 other worktrees, or 10 on a Linux host that
[restricts mounting many worktrees](platforms.md#many-worktrees). If a repository has more, it mounts the most
recently used ones and warns you.

`git worktree prune` leaves hidden worktrees and those beyond the limit alone as well, because hotdesk puts an empty
`.git` file in their place. Some worktrees are not protected, so run `git worktree prune` on the host and not in the
VM if you have any of them:

- **Added or moved during a session:** the VM only sees them in the next session.
- **In a place that no VM may see**, such as `/tmp` on Linux: hotdesk warns you about them.

Worktrees inside the project folder are part of it: the agent can change them, and `other-worktrees = false` does not
hide them.

If a worktree is deleted or replaced while hotdesk starts, the start fails. Start hotdesk again. This can also happen
while a dev shell is being prepared.

## Other folders

```toml
[mounts]
notes = "~/notes"
reference = { path = "~/reference-data", read-only = true }
```

```sh
hotdesk --add-dir ~/notes --add-dir ~/reference-data:ro claude
```

Extra mounts are writable by default. Read-only mounts are enforced by the host, so not even root inside the VM
can write to them. For the same folder, `--add-dir` overrides the configuration file. If two entries or flags
refer to the same folder with different permissions, writable wins.

Mounting a linked Git worktree also mounts its shared Git metadata with the same access mode, though not its
other worktrees.

A writable folder may be nested inside a read-only mount. The reverse—nesting a read-only mount inside a
writable one—is an error, because the VM could bypass the restriction.

## What cannot be mounted

hotdesk refuses to mount folders containing the entire home directory, hotdesk's own data, or host/VM system
directories (including anything under `/tmp` on Linux). It also rejects filesystems that the platform cannot
share safely.

There is a limit of roughly 20 mounts per VM. hotdesk reserves a few for internal use, and the
[dev shell](../dev-shells/storing.md), [caches](../storage/caches/overview.md), [Docker storage](../storage/docker.md), and
[Nix builds](../storage/nix.md) count toward this limit (caches sharing a key count once). All other worktrees
of the project together count as a single mount, except on a Linux host that
[restricts mounting many worktrees](platforms.md#many-worktrees), where each one counts separately.

## What an agent can influence

Git worktrees and submodules link to each other through plain files that an agent can edit. To stop an agent
from pointing those references at arbitrary host folders for the next VM, hotdesk only follows a Git reference
when both sides point back to each other and the other side really is a Git directory; otherwise you must mount the Git
directory explicitly. Folders swapped out during VM startup are never followed. Known gaps remain:

- An agent can delete the project's `.git` entry so the next session treats an enclosing repository as the
  project. hotdesk detects this for worktrees and submodules of that enclosing repository (though an agent can
  obscure it), and does not detect unrelated nested repositories.
- An agent can edit Git metadata to claim another folder is the main worktree, granting the next VM read-only
  (not write) access to that folder.
- A dev shell from [a branch or a commit](../dev-shells/versions.md#protection-of-the-host) is read from Git data that
  an agent in another session could replace at that moment.
- If a dev shell comes from a worktree outside the project, and that worktree is inside its main worktree, an agent
  that can write to its repository can make hotdesk use files of the main worktree for it.
- A path passed via `--add-dir` may traverse a symlink an agent can modify; hotdesk prints the resolved target
  so you can verify it. In a configuration file, such a symlink is an error because you do not see its target on
  every run.
- An agent can make a subfolder look like a new project, which affects its [project files](../configuration/project-files.md#limits).

## Known problem

On macOS, Git inside the VM can fail with "Permission denied" in local clones that share object files via hard
links (the default for `git clone` of a local path). Cloning with `git clone --no-hardlinks` avoids the issue.
The root cause is not yet confirmed.
