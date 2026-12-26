# VM runtime

## Life of a VM

- Every session gets its own VM. There is no pool of waiting VMs and no daemon: one
  hotdesk process owns one VM.
- The system disk is a copy-on-write clone of a template, so creating it is instant and
  uses no space until something is written.
- A new template never replaces one that a running VM uses.
- The VM is deleted when the agent exits. Whatever a crash leaves behind is cleaned up
  by a later start.
- A VM that crashes, restarts or can no longer be reached ends its session, because nothing in
  it can be continued. The user sees what it reported.
- Files that an agent writes go to disk, never to a RAM disk.

## Resources

VMs are small by default, and projects that need more say so in their configuration.
Memory is a limit, not a reservation. Several busy VMs can still exceed what the host
has, so hotdesk should warn about that.

A VM can only run VMs of its own, or programs for another processor, if the [configuration](extensions.md) asks for it
and the platform allows it.

## Mounts

_Milestone "Mounts"._ Before it, a VM sees nothing of the host.

- The project appears in the VM at the same absolute path as on the host. Paths in
  messages, Git metadata and session history therefore match on both sides. Links in this path
  are resolved first. The program starts in the folder in which the user started hotdesk. If the
  project is another folder, or has another path than the user sees, hotdesk says so.
- If the repository has several Git worktrees, its shared Git data is mounted too, and **the
  other worktrees are mounted read-only**. Otherwise they would look deleted from inside the
  VM, and Git's cleanup would remove them from the repository. The agent can also use them for
  reference. This includes files that Git ignores, so the user can switch it off. If there are very
  many, only those that were used last can be read. Git still knows about those that the VM does not see.
- The user can add further folders, with an option or in the [configuration](configuration.md#a-project). If one is a linked Git worktree, its shared Git data
  is mounted as well, so that Git works there. Its other worktrees are not. If the Git data of a
  read-only folder cannot be used, hotdesk warns and only mounts the folder.
- **Read-only folders are enforced by the host.** Even root in the VM cannot write to them.
  A platform that cannot guarantee this must refuse a read-only mount.
- **Folders may contain each other.** A writable folder inside a read-only one stays writable. The
  reverse cannot be guaranteed, because root could use the outer folder: asking for it is an
  error, whatever needs the outer one to be writable. A worktree inside a writable folder is simply
  a part of it.
- **A session cannot choose what the next one sees.** An agent can change the files with which the
  parts of a repository refer to each other. hotdesk follows such a reference only if the other
  side refers back, which a folder outside of the agent's reach does not do. Git data that is
  stored elsewhere without such a reference has to be added by the user. A folder that is replaced
  while a VM starts is not followed either. Some exceptions remain:
  - The project is found by its `.git`. Without it, a repository further out becomes the project.
    hotdesk notices this for worktrees and submodules of that repository, but only as a
    protection against accidents. An agent can hide it, and independent repositories inside each
    other are not noticed.
  - A shared Git folder can claim to have a main worktree. The next VM can then read the folder
    around it, but not write to it.
  - A path that the user adds with an option may lead through a link that an agent can change. hotdesk says so
    if a link takes it elsewhere. For a mount in the configuration, such a link is an error, because the file
    stays the same while an agent can change the link at any time.
- **Some folders are refused:** those that contain the whole home folder, hotdesk's own data, or
  belong to the system of the VM or the host. The latter includes everything in Linux's `/tmp`. Folders on volumes that the platform cannot share
  safely are refused too.
- **Clones that share files with another repository can cause trouble on a Mac.** A plain `git clone` of a local
  repository uses hard links. In an experiment, Git in the VM sometimes failed with "Permission denied" in such a
  clone, apparently while a program on the Mac read the other repository. The cause is not proven.
  `git clone --no-hardlinks` avoids it.
- **What the agent has written is on the host when the session ends**, also after a signal.
  hotdesk waits for this, but not forever, and the user can [quit earlier](#the-end-of-a-session). It says so if it
  cannot be sure, also when the VM is lost.

## The end of a session

When the program in the VM has ended, hotdesk makes sure that the project's files are stored, saves caches and what Nix has
built, and cleans up. Usually, nobody notices that. If it takes longer, the same rule applies to all of it:

- **The first Ctrl-C only shows a message:** what hotdesk is doing, and what is lost by quitting now.
- **The next one forces the exit**, whatever hotdesk is doing, even if it hangs. It gets a short moment to stop in an
  orderly way, and is ended after that.
- **A forced exit leaves no VM behind**, does not damage what was saved before, and says what was lost. The next start
  removes files that are left.
- **Repeated signals right after the message do not count**, because one press can cause several. A key that is held counts
  again only after it was released, or after a few seconds, so that a forced exit always stays possible.
- **A signal that has ended the session does not count either.** It is not about the end.
- **Other requests to stop count like Ctrl-C.** Closing the window ends the session, but forces nothing.
- The exit status tells that there was a signal, also if everything was finished after the message.
- **Every new step follows the same rule.** It says what it does and what is lost by quitting, and can be stopped at any
  moment without damaging what was saved before.

During the session, Ctrl-C belongs to the program in the VM. While a VM starts, one is enough.

Sometimes, the operating system cannot end the process of a VM, even if it is killed. hotdesk waits a few seconds, says
which process it is, and goes on or ends without it. If there are caches to save, it waits longer, because they are lost
if the VM does not end. The files of the VM stay until the process is gone, and the next start after that removes them.
Other starts do not wait for it. Another program can get the same process ID later, above all after a restart of the
computer. hotdesk leaves it alone, and the files stay. `hotdesk doctor` says which folder the user can delete then.

## Terminal

The session behaves like a local one: colours, resizing, Ctrl-C, clipboard and piped
input work, and the exit status is passed on. If input or output is not a terminal, the program
in the VM does not get one either, so that data passes through unchanged. A program that suspends
itself, as some do after Ctrl-Z, continues at once, because there is no shell to return to. The user can also open a plain shell in the
same environment instead of starting an agent.

The agent has full administrator rights inside the VM.

## Platforms

The core describes the VM it wants: kernel, disks, folders, connections to the host, CPUs
and memory. A backend turns this into a running VM. Nothing outside a backend may assume
a particular platform.

### macOS

- Uses Apple's Virtualization framework through an existing, small command-line tool.
  hotdesk does not bring its own hypervisor. It may carry small patches until upstream has
  them.
- Copy-on-write clones come from the file system. They only work within one volume and
  the Nix store is a separate one, so each new template is first copied out of the store.
- Only Apple silicon is supported.

### Linux

- Uses KVM through Cloud Hypervisor, and virtiofsd for the shared folders. hotdesk brings both. There is no
  choice of another hypervisor. It must support shared folders, which rules out those built only for disks
  and network cards. It must also keep each VM's connections to the host apart from those of others, which
  rules out the usual way of QEMU: a VM could reach servers of the host that only trust the host itself.
- The same image and the same behaviour as on macOS, except for what is listed here.
- **No administrator is needed**, only access to KVM. If that is missing, hotdesk says why no VM can start.
- **The disk of a VM only contains its changes.** Everything else comes from the template, which works on
  every file system. When a disk is kept, such as a prepared dev shell or a cache, it becomes a complete one.
  This takes no time where the file system can clone files, and otherwise as long as copying it.
- **Nothing survives hotdesk.** If it is killed, its VM ends at once, and not only with the next start.
- **Files that a VM creates belong to the user**, whoever has created them in the VM. There, all files in shared
  folders seem to belong to the agent, also those of other users of the host.
- **The program that shares a folder cannot read or change the user's other files.** Root in the VM can send it requests
  that no normal system would, for example to rename a file outside of the folder. Linux itself refuses these,
  through Landlock: the program can only read and write in this folder, or only read if the folder is read-only,
  apart from the programs of the system. Only if an agent took over this program itself, it could still see that
  other files exist and change their permissions. The limit needs Linux 6.2 or newer.
  Without it, hotdesk refuses to start.
- **If this program fails, the session ends** with a message. Otherwise, programs in the VM would wait for their
  files forever.
- **hotdesk works inside a hotdesk VM** if that has KVM. The start is only fast if the outer VM can give out
  its memory in large pieces, for which its system has to be set up.
- **Programs with the set-uid bit** can be created in a writable folder, unlike on a Mac. They belong to the user,
  so another user of the host who can reach and start one would get the user's rights.
- If the host sleeps while a VM runs, nobody corrects the VM's clock afterwards.
- Only ARM so far. Nothing in the design depends on it, but the package for x86 is missing.
