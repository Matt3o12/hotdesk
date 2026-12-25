# Storage

VMs are thrown away, so everything that should be reused is kept on the host. All of it
can be deleted at any time, at the cost of a slower next start. Nothing here is the only copy of
the user's work.

Of a session itself, only [caches](#simple-cache) and mounted folders, such as the project and the agent's
state, survive.

## Decisions of the user

What the user has answered is not a cache and is kept separately, in `~/.local/state/hotdesk`: which projects the
agent may trust, and to which [group](configuration.md#project-groups) a project belongs. Freeing space does
not touch it. If it is deleted, hotdesk or the agent asks again. If the answer about a group is damaged, hotdesk
refuses to start instead, because it no longer knows what the user has said.

Like all of hotdesk's own data, it never appears in a VM. An agent could otherwise answer for the user.

## Prepared dev shells

A dev shell is kept as a complete system disk on which it is already installed. It is written once, by
the VM that prepares the shell. Each session gets a copy of it, which takes no time and no space
until the session changes something. Any number of VMs can therefore use a shell at the same time,
none can change it for others, and deleting it does not affect those that are still running.

- **It contains nothing that tells VMs apart**, such as a machine's identity or logs.
- **It does not contain the project**, except for files that the shell itself uses, such as a script that
  it refers to. The copy of the flake is deleted once the shell is ready.
- **It belongs to one project.** A flake can influence how Nix works while its shell is prepared, and
  this must not reach other projects. Two projects with the same flake therefore each have a disk.
- **All worktrees of a repository are one project here.** They share a Git folder that each of them can
  write to, so they are not protected from each other anyway.
- It takes the space of its tools. The system itself is shared with other disks where the file system
  can do that.

The host's own Nix store is not used, because macOS cannot represent all Linux packages
in it faithfully: its file names ignore upper and lower case.

## Mount or cache?

|                 | Mount                                | Cache                                     |
| --------------- | ------------------------------------ | ----------------------------------------- |
| **Belongs to**  | The user. It is a folder on the host | hotdesk. The host only sees a closed file |
| **Use it for**  | Files that the host needs as well    | Files that a tool can create again        |
| **Several VMs** | See each other's changes at once     | Do not see each other                     |
| **File system** | The host's, reached through the VM   | Linux's own, inside the VM                |
| **If deleted**  | The user's data is lost              | The next session is slower                |

A cache is not a mount of a folder such as the host's `~/.cache`. Programs for macOS and Linux would mix
there, file names on a Mac usually ignore upper and lower case, and file locks may not work between VMs.
Every VM has its own kernel, unlike containers, and tools such as Cargo or Nix rely on locks when several
processes use one folder.

## Simple cache

_Milestone "Simple cache"._

A cache has a name and a path in the VM at which it appears. The configuration lists them, see
[configuration](configuration.md#caches). There is only one type at first, called **copy**:

- **Each session starts with its own copy** of what was saved last. Like the copy of a dev shell, it takes
  no time and no space until something changes. On Linux, saving it can take as long as copying all caches of
  the project, see [vm-runtime](vm-runtime.md#linux). Any number of VMs can use a cache at the same time, and
  none has to wait.
- **When a session ends, its copy replaces the saved one.** The session that ends last wins. Copies are not
  merged: if two sessions run at the same time and each downloads something, only the downloads of the one
  that ends last are kept.
- **At the end, everything that still runs in the VM is stopped**, such as a server in the background. Only then
  can the copy be saved completely. This also happens if the user closes the terminal or hotdesk receives a
  signal. A further signal ends the wait, and the copy is lost.
- **It is replaced completely or not at all.** If a VM crashes or is killed, or the copy cannot be saved, the next
  session starts with what was saved before. hotdesk says so if it can.
- **A session that has not changed anything does not save.** A short look around next to a long session
  therefore does not undo its work.
- **A session only sees what was saved when it started.** Next to a long session, a second one builds again what
  the first has already built.
- **All caches of this type are saved together**, so they always fit each other. They share one disk, and
  each appears at its own path. More caches therefore do not make the start slower.
- **Deleting is final, and applies to all caches of a project.** Sessions that still run keep their copy, but
  do not bring it back.
- **The host never reads the content.** It creates an empty disk and from then on only copies it, because an
  agent decides what is on it.
- A VM that prepares a dev shell gets no caches, because it runs code of the project before the session.
- **The agent is told which folders are caches**, because they are kept but the host does not see what is in them.
- It grows until the user deletes it. It is not part of the host's backups, as far as the platform allows that.

**A cache belongs to one project** unless the user chooses [something else](#better-caches), and all worktrees of a
repository are one project, as with dev shells. A new worktree therefore starts with the downloads and build output of
the others. An agent can put a changed program into a cache, and the next session may run it. This does not reach other
projects.

**The path** is in the home folder or in the project:

- In the project, the cache covers a folder of the host. With a cache at `target`, build output for Linux
  stays apart from that of the host, and no tool has to be told about another folder. The host may get an
  empty folder at this place.
- Programs can empty the folder of a cache, but not delete or rename it. `cargo clean`, for example, deletes
  everything in `target`, which gives the space back, and only then reports an error.
- It cannot be the home folder or the project itself, and caches cannot contain each other.
- It has to be a real folder. If there is a link or a file at this place, hotdesk refuses to start instead
  of covering something else.
- The folder in which hotdesk was started cannot be covered.
- Other mounted folders, such as the agent's state and Git's data, cannot be covered, not even in part.
- It should not contain logins or settings. Cargo's whole folder, for example, contains both, but its
  downloads have a folder of their own.

What Nix has built or downloaded into its store is not covered by this. The store is part of the
system, and its database has to match it. Keeping it needs more than a path, see [below](#nix-builds).

## Better caches

_Milestone "Better caches"._ A cache can have a [key](configuration.md#who-shares-a-cache) that says who shares it: a
repository, a worktree, all projects, or some projects that the user chooses. Before it, every cache belongs to
a repository.

- **Everything else stays the same for each key.** A session gets its own copy, and the one that ends last wins.
- **All caches with the same key are saved together.** A session also replaces those that it does not use itself with
  the state from its start. This matters if projects with different caches share a key and run at the same time.
- **A cache per worktree suits build output.** Sessions in different worktrees then do not replace each other's
  work. It needs more space.
- **A new worktree starts with a copy** of what was saved last for any worktree of the repository, so it does not have
  to build everything again.
- **When a worktree is gone, its caches are deleted** at the end of the next session in the same repository, so that no
  start has to wait for it. The folder has to be missing, and Git must not know the worktree any more. One on a disk
  that is not connected is kept.
- **Caches of a project that is gone stay**, because no session looks after them any more. The user can delete them all
  with [one command](cli.md#commands).
- **Shared caches suit downloads**, which are the same for all projects.
- **Deleting the caches of a project includes those of its worktrees**, but not those that other projects can use. These
  are deleted by naming their key, see [cli](cli.md#commands).

## Nix builds

_Milestone "Nix builds"._ What Nix builds in a session is gone at its end, and the next one builds it again. hotdesk will
keep the results outside of the store, where Nix looks before it builds something. Nix is a part of every VM, so this
needs no setting to switch it on. The design is open.

## Ideas for caches

These are not designed yet.

- **Shared:** one folder that several VMs write to at once. It cannot be a Linux disk, because two kernels
  would destroy it. It has to be a folder of the host with the limits above, so it only suits tools that
  need no locks and never change a finished file.
- **Service:** a program on the host answers requests from all VMs, for example a compiler
  cache or a package mirror. See [extensions](extensions.md). It is probably better than a shared folder
  wherever a tool supports it.

Also size limits, deleting caches that were not used for a long time, and saving a cache during a long session.
