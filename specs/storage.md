# Storage

VMs are thrown away, so everything that should be reused is kept on the host. Of a session itself, only these survive:

- mounted folders, such as the project and the agent's state, see [vm-runtime](vm-runtime.md#mounts)
- [caches](#simple-cache)
- [Docker images](#docker-images)
- [what Nix has built](#nix-builds)

The last three and [prepared dev shells](#prepared-dev-shells) can be deleted at any time, at the cost of a slower next start or
build. None of them is the only copy of the user's work. `hotdesk cache` [shows and deletes](cli.md#caches) all but the dev
shells.

Most of it is saved at the end of a session. The user can [force hotdesk to quit](vm-runtime.md#the-end-of-a-session) instead of
waiting. Then, and also if the VM crashes, what was not saved yet is lost, and what was saved before stays as it was.

## Who can change what

An agent decides what its session leaves behind, and a later session may run it.

| What                                       | Who shares it                                                       | When others get a change |
| ------------------------------------------ | ------------------------------------------------------------------- | ------------------------ |
| [Prepared dev shell](#prepared-dev-shells) | All worktrees of the repository with its flake                      | Never. It is only copied |
| [Cache](#simple-cache)                     | All worktrees of a repository, or as its [key](#better-caches) says | In the next session      |
| [Docker images](#docker-images)            | All worktrees of a repository                                       | In the next session      |
| [Nix builds](#nix-builds)                  | All worktrees of a repository                                       | At once                  |

- **Worktrees of a repository are not protected from each other.** They share a Git folder that each of them can write to
  anyway. A new worktree therefore starts with the downloads and results of the others.
- **Other projects are out of reach**, unless the user gives a cache a key that they share. Such a cache also connects
  projects of different [groups](configuration.md#project-groups).
- **The host never runs what a VM has stored, and does not look into the files.**
- **The VM that prepares a dev shell gets no caches, Docker images or Nix builds.** It runs code of the project before the
  session, and a session could otherwise change what is prepared.
- **A project is known by its path.** Another one that is moved there later gets what was kept for the first.

## Decisions of the user

What the user has answered is not a cache and is kept separately: which projects the agent may trust, and to which
[group](configuration.md#project-groups) a project belongs. Freeing space does not touch it. If it is deleted, hotdesk or the
agent asks again. If the answer about a group is damaged, hotdesk refuses to start instead, because it no longer knows what
the user has said.

It never appears in a VM. An agent could otherwise answer for the user. For trust, there is an
[exception](agent-runtimes.md#claude-code) that only concerns the agent's own project.

## Prepared dev shells

A [dev shell](dev-shells.md) is prepared once and kept with the system on which it is installed. Each session gets a copy, which
takes no time and no space until something changes. Any number of VMs can therefore use a shell at the same time, none can change
it for others, and deleting it does not affect those that are still running.

- **It contains nothing that tells VMs apart**, such as a machine's identity or logs.
- **It does not contain the project**, except for files that the shell itself uses, such as a script that it refers to.
- **Only those who use the same flake [share it](dev-shells.md#who-shares-it).** A flake can influence how Nix works while its
  shell is prepared, and this must not reach others. Two repositories with a copy of the same flake therefore each have their
  own.

The host's own Nix store is not used, because macOS cannot represent all Linux packages in it faithfully: its file names
ignore upper and lower case.

## Mount or cache?

|                 | Mount                                | Cache                                     |
| --------------- | ------------------------------------ | ----------------------------------------- |
| **Belongs to**  | The user. It is a folder on the host | hotdesk. The host only sees a closed file |
| **Use it for**  | Files that the host needs as well    | Files that a tool can create again        |
| **Several VMs** | See each other's changes at once     | Do not see each other                     |
| **If deleted**  | The user's data is lost              | The next session is slower                |

A cache is not a mount of a folder such as the host's `~/.cache`. Programs for macOS and Linux would mix there, file names on
a Mac usually ignore upper and lower case, and file locks may not work between VMs. Tools such as Cargo or Nix rely on locks
when several processes use one folder.

## Simple cache

A cache has a name and a path in the VM at which it appears. The [configuration](configuration.md#caches) lists them.

- **Each session starts with its own copy** of what was saved last. Any number of VMs can use a cache at the same time, and
  none has to wait. The copy takes no time and no space until something changes. Only saving can be slow on
  [Linux](vm-runtime.md#linux).
- **When a session ends, its copy replaces the saved one.** The session that ends last wins, and copies are not merged. If two
  sessions download something at the same time, only the downloads of the one that ends last are kept.
- **A session that has not changed anything does not save.** A short look around next to a long session therefore does not
  undo its work.
- **It is replaced completely or not at all.** If a VM crashes, or the copy cannot be saved, the next session starts with what
  was saved before. hotdesk says so if it can.
- **Everything that still runs in the VM is stopped before**, such as a server in the background, because the copy would not be
  complete otherwise.
- **Deleting is final.** Sessions that still run keep their copy, but do not bring it back.
- **The agent is told which folders are caches**, because they are kept but the host does not see what is in them. It is also
  told which of them other projects share.
- **It grows until the user deletes it**, or a tool in a session deletes something in it. All caches that are saved together can
  take up to 256 GiB. They are not part of the host's backups, as far as the platform allows that.

**The path** is in the home folder or in the project:

- In the project, the cache covers a folder of the host. With a cache at `target`, build output for Linux stays apart from that
  of the host, and no tool has to be told about another folder. The host may get an empty folder at this place.
- Programs can empty the folder of a cache, but not delete or rename it. `cargo clean`, for example, deletes everything in
  `target` and only then reports an error.
- It cannot be the home folder or the project itself, and cannot cover the folder in which hotdesk was started. It cannot contain
  another cache or a mounted folder, or be in one, except for the project. Git's data and the agent's state cannot be covered either.
- It has to be a real folder. If there is a link or a file at this place, hotdesk refuses to start instead of covering something
  else.
- It should not contain logins or settings. Cargo's whole folder, for example, contains both, but its downloads have a folder of
  their own.

## Better caches

A cache can have a [key](configuration.md#who-shares-a-cache) that says who shares it: a repository, which is the default, a
worktree, all projects, or some projects that the user chooses.

- **All caches with the same key are saved together**, so they always fit each other. A session also replaces those that it does
  not use itself with the state from its start. This matters if projects with different caches share a key and run at the same
  time.
- **Each key is saved by itself.** If the caches with one key cannot be saved, the others still are.
- **The number of keys in a session is limited**, together with the number of [mounted folders](vm-runtime.md#mounts).
- **A cache per worktree suits build output.** Sessions in different worktrees then do not replace each other's work. It needs more
  space.
- **A new worktree starts with a copy** of what was saved last for any worktree of the repository, so it does not have to build
  everything again.
- **When a worktree is gone, its caches are deleted** at the end of a later session in the same repository, so that no start has to
  wait for it. The folder has to be missing, and Git must not know the worktree any more. One on a disk that is not connected is
  therefore kept. An agent can change what Git knows, but at worst, caches of its own repository are kept or deleted.
- **Caches of a project that is gone stay** until the user runs [`hotdesk cache cleanup`](cli.md#caches), because no session looks
  after them any more.
- **Shared caches suit downloads**, which are the same for all projects. Deleting the caches of a project includes those of its
  worktrees, but not these. They are deleted by naming their key.

## Docker images

Each session with [Docker](extensions.md#docker) keeps its images and its build cache for later ones. They are handled like a
cache of the repository: each session starts with its own copy, and the one that ends last wins. Two sessions that download images
at the same time therefore only keep those of one.

- **They are independent of the caches.** A session without Docker neither needs nor changes them, and a problem with one does not
  affect the other. They count as one more key for the limit.
- **Only images, their names and the results of builds stay.** This is a list of what stays, not of what is removed, and it is
  enforced before Docker can start, whatever an earlier session has left there. No container, volume or network comes back, nothing
  starts by itself, and Docker always has the settings of a new VM.
- **An earlier session can do more than change the images.** It can also make Docker change or delete whatever the next session may
  write to, also in another worktree.
- **Running containers is no change**, and neither is a build whose results were all there before. Such a session does not save.
- **They are only saved once Docker has stopped properly.** If it does not do that in time, they stay as they were, and hotdesk says
  so.
- **They grow like caches**, with the same limit. `docker image prune` and `docker builder prune` in a session make them smaller, once
  it has ended.
- If Docker cannot read them and does not start in any session, `hotdesk cache delete` helps. It also deletes the project's caches
  and Nix builds.

## Nix builds

What Nix builds in a session is kept for others of the same repository, so `nix build` or `nix flake check` only builds what is
new. This is the **build cache**, a part of the [Nix extension](extensions.md#nix).

- **All sessions use it at the same time**, unlike other caches. They can use a result as soon as it is saved, and none replaces the
  work of another. This needs no locks, because a result appears completely or not at all, and is only
  replaced as a whole.
- **Only what Nix has built is kept**, including sources that it has fetched for a build. What comes from another binary cache is not,
  because Nix can get it there again.
- **Builds do not wait until something is saved.** At the end of a session, hotdesk waits for the rest, but only for a few minutes.
- **It only ever costs time.** If something in it is missing or damaged, Nix builds it again. If it cannot be used at all, hotdesk says
  so and starts without it.
- **Its size is limited** to about 10 GB per repository. What was not used for the longest time is deleted first, at the end of a
  session. During one, it can become larger.
- **Deleting does not disturb sessions that still run.** They can add to it again.
- **A changed result cannot replace a package from a signed cache**, because Nix asks those first. This only holds as long as Nix can
  reach them.
- **The host does not trust it.** It never looks into the files, follows no links, and deletes whatever does not belong there.
- **A session cannot use it to write to files that only another session may change.** Links in it lead nowhere, also in a VM.
- **A hostile session can make Nix hang in other sessions** of the same repository while it runs. hotdesk does not prevent that.
- **It counts as one of the [mounted folders](vm-runtime.md#mounts)**, whose number is limited.

The store itself ends with the VM. Keeping it instead would bind the results to one dev shell and one image. Later sessions would also
run the agent, Nix and the dev shell from a store that an earlier agent could change.

**Limits:** Nix only reuses complete build steps. If a file changes, every step that uses it is built again. Nix also evaluates a flake
again in each session.

## Ideas for caches

These are not designed yet.

- **Shared:** one folder that several VMs write to at once. It cannot be a Linux disk, because two kernels would destroy it. It has to
  be a folder of the host with the limits above, so it only suits tools that need no locks and never change a finished file.
  The [build cache of Nix](#nix-builds) works like this, but `[caches]` does not offer it.
- **Service:** a program on the host answers requests from all VMs, for example a compiler cache or a package mirror. See
  [extensions](extensions.md). It is probably better than a shared folder wherever a tool supports it.

Also size limits that the user can choose, deleting caches that were not used for a long time, and saving a cache during a long session.
