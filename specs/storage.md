# Storage

VMs are thrown away, so everything that should be reused is kept on the host. All of it
can be deleted at any time, at the cost of a slower next start. Nothing here is the only copy of
the user's work.

Of a session itself, only [caches](#simple-cache), [Docker images](#docker-images), [what Nix has built](#nix-builds) and mounted folders, such as the
project and the agent's state, survive.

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
  signal. The user can [force hotdesk to quit](vm-runtime.md#the-end-of-a-session), and what is not saved yet is lost.
- **It is replaced completely or not at all.** If a VM crashes or is killed, or the copy cannot be saved, the next
  session starts with what was saved before. hotdesk says so if it can.
- **A session that has not changed anything does not save.** A short look around next to a long session
  therefore does not undo its work.
- **A session only sees what was saved when it started.** Next to a long session, a second one builds again what
  the first has already built.
- **All caches of this type are saved together**, so they always fit each other. They share one disk, and
  each appears at its own path. More caches therefore do not make the start slower. Caches with different
  [keys](#better-caches) are on different disks.
- **Deleting is final, and applies to all caches of a project.** Sessions that still run keep their copy, but
  do not bring it back.
- **The host never reads the content.** It creates an empty disk and from then on only copies it, because an
  agent decides what is on it.
- A VM that prepares a dev shell gets no caches, because it runs code of the project before the session.
- **The agent is told which folders are caches**, because they are kept but the host does not see what is in them. It is
  also told which of them other projects share.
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
system, and its database has to match it. What Nix has built is kept in another way, see [below](#nix-builds).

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
  that is not connected is kept. If there are too many to do this quickly, later sessions delete the rest. A failure is
  only mentioned.
- **An agent can change what Git knows**, but not more than that: at worst, caches of its own repository are kept or
  deleted. If it makes the list very long, hotdesk stops reading it and keeps everything.
- **Each key is saved by itself.** If the caches with one key cannot be saved, the others still are.
- **The number of keys in a session is limited**, together with the number of mounted folders, because each needs a device
  of the VM. Too many are an error before the VM starts.
- **Caches of a project that is gone stay**, because no session looks after them any more. The user can delete them all
  with [one command](cli.md#commands).
- **Shared caches suit downloads**, which are the same for all projects.
- **Deleting the caches of a project includes those of its worktrees**, but not those that other projects can use. These
  are deleted by naming their key, see [cli](cli.md#commands).

## Docker images

_Milestone "Containers"._ Each session with [Docker](extensions.md#docker) keeps its images and its build cache for later
ones. They are handled like a cache with the key `:repo`: all worktrees of a repository share them, each session starts
with its own copy, and the one that ends last wins. Two sessions that download images at the same time therefore only
keep those of one.

- **They are on a disk of their own**, because they can take many GB. A session without Docker neither needs nor changes
  them, and a problem with one disk does not affect the other. It counts for the limit of keys and folders.
- **Only images, their names and the results of builds stay.** This is a list of what stays, not of what is removed. The
  VM deletes everything else from its copy before Docker can start, whatever an earlier session has put there. No
  container, volume or network comes back, nothing starts by itself, and Docker always has the settings of a new VM.
- **Worktrees are not protected from each other**, as with the shared Git folder. An earlier session can change what is in
  the images. It can also make Docker change or delete whatever the next session may write to, also in another worktree.
- **A session that has not changed them does not save**, even if it has run containers, or builds whose results were all
  there before. A build that fails counts if it has stored something for the next one.
- **They are only saved once Docker has stopped properly.** If it does not do that in time, they stay as they were, and
  hotdesk says so.
- **There is no size limit.** `docker image prune` and `docker builder prune` in a session make them smaller. The host
  gets the space back when this session ends, unless one that still runs has a copy.
- `hotdesk cache` [shows and deletes them](cli.md#commands). If Docker cannot read them and does not start in any session,
  `hotdesk cache delete` helps.

## Nix builds

_Milestone "Nix builds"._ What Nix builds in a session is kept for others of the same repository, so `nix build` or
`nix flake check` only builds what is new. This is the **build cache**, a part of the [Nix extension](extensions.md#nix).

- **It is a binary cache in a folder of the host**, which all sessions of a repository mount at the same time. Nix can
  use a plain folder in this way, without a server. The store itself stays in the VM and ends with it.
- **It needs no locks**, unlike other caches. A result appears completely or not at all. It is never changed
  afterwards, only replaced as a whole if the same is built again. Two sessions can therefore save the same one.
- **Other sessions can use a result as soon as it is saved**, also those in other worktrees. None replaces the work of
  another.
- **Only what Nix has built is kept**, including sources that it has fetched for a build. What comes from another binary
  cache is not, because Nix can get it there again.
- **Saving happens in the background**, right after each build, and builds do not wait for it. At the end of a session,
  hotdesk waits for the rest, but only for a few minutes. The user can
  [force it to quit](vm-runtime.md#the-end-of-a-session). Then, or if the VM crashes, only what was not saved yet is
  lost.
- **It only ever costs time.** If something in it is missing or damaged, Nix builds it again.
- **Its size is limited** to about 10 GB per repository. What was not used for the longest time is deleted first, at the
  end of a session. During one, it can become larger. If there is too much to do this quickly, the
  next sessions that change something in it go on.
- **Deleting does not disturb sessions that still run.** If Nix does not find a result any more, it gets it somewhere else
  or builds it again.
- **It takes less space than keeping the store.** Results are compressed, and a dev shell or a downloaded package is not
  in it. While a session runs, its own results exist a second time in its store.
- **An agent can put a changed result into it**, and other sessions may use it at once. As with other caches, this does
  not reach other projects. Nix asks the signed caches first, so a changed result cannot replace a package that they
  have. This only holds as long as Nix can reach them.
- **The host does not trust the folder.** It only looks at names, sizes and dates, follows no links, and deletes whatever
  does not look like a part of a result.
- **Links in the folder lead nowhere, also in a VM.** Otherwise, one session could make another one write to a file that
  only the other one may change.
- **It never prevents a start.** If the folder cannot be used, hotdesk says so and starts without the build cache.
- **A hostile session can make Nix hang in other sessions** of the same repository while it runs, by what it puts into
  the folder. hotdesk does not prevent that.
- **It counts as one of the mounted folders**, whose number is limited.
- **The VM that prepares a dev shell does not get it.** A session could otherwise change what is prepared.

Keeping the store of a session instead would bind the results to one dev shell and one image. Later sessions would also
run the agent, Nix and the dev shell from a store that an earlier agent could change.

**Limits:** Nix only reuses complete build steps. If a file changes, every step that uses it is built again. Nix also
evaluates a flake again in each session.

## Ideas for caches

These are not designed yet.

- **Shared:** one folder that several VMs write to at once. It cannot be a Linux disk, because two kernels
  would destroy it. It has to be a folder of the host with the limits above, so it only suits tools that
  need no locks and never change a finished file. The [build cache of Nix](#nix-builds) works like this, but
  `[caches]` does not offer it.
- **Service:** a program on the host answers requests from all VMs, for example a compiler
  cache or a package mirror. See [extensions](extensions.md). It is probably better than a shared folder
  wherever a tool supports it.

Also size limits, deleting caches that were not used for a long time, and saving a cache during a long session.
