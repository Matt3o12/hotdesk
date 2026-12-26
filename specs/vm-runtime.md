# VM runtime

## Life of a VM

- **Every session gets its own new VM**, which is deleted when the session ends. There is no pool of waiting VMs and
  no daemon: one hotdesk process owns one VM.
- **Starting is fast, and an unused disk takes no space**, because VMs share what they have not changed. An update of
  hotdesk does not affect VMs that run.
- **A later start cleans up** whatever a crash leaves behind.
- **A VM that crashes, restarts or can no longer be reached ends its session**, because nothing in it can be continued.
  The user sees what it reported.
- **Files that an agent writes go to disk**, never to memory, also temporary ones.

## Resources

VMs are small by default, and projects that need more say so in their [configuration](configuration.md). Memory is a
limit, not a reservation, so several busy VMs together can exceed what the computer has. A single VM that is larger than
the computer is an error.

A VM can only run VMs of its own, or programs for another processor, if an [extension](extensions.md) is switched on
and the platform allows it.

## Mounts

- **The project appears at the same absolute path as on the host.** Paths in messages, Git metadata and session history
  therefore match on both sides. Links in this path are resolved first. The program starts in the folder in which the
  user started hotdesk. If the project is another folder, or has another path than the user sees, hotdesk says so.
- **The other worktrees of the repository are read-only**, and its shared Git data is writable. Without them, Git in the
  VM would take them for deleted and forget them. The agent can also use them for reference. This includes files that Git
  ignores, so the user can switch it off with [`other-worktrees`](host-configuration.md#git). If there are very many, only
  those that were used last can be read.
- **The user can add folders**, with an option or in the [configuration](configuration.md#a-project). If one is a
  linked Git worktree, its shared Git data is mounted as well, but not its other worktrees. If the Git data of a
  read-only folder cannot be used, hotdesk warns and only mounts the folder.
- **Read-only folders are enforced by the host.** Even root in the VM cannot write to them.
- **Folders may contain each other.** A writable folder inside a read-only one stays writable. The reverse is an error,
  because root could use the outer folder.
- **Files that a VM creates belong to the user** on the host, whoever has created them in the VM.
- **There is room for about 20 folders**, including a few that hotdesk needs itself. [Caches](storage.md) count as well, but
  those with the same key only once. Too many are an error before the VM starts.
- **Some folders are refused:** those that contain the whole home folder, hotdesk's own data, or belong to the system of
  the VM or the host, which includes everything in Linux's `/tmp`. Folders on volumes that the platform cannot share
  safely are refused too.
- **What the agent has written is on the host when the session ends**, also after a signal. hotdesk waits for this, but
  not forever, and says so if it cannot be sure.

### A session cannot choose what the next one sees

An agent can change the files with which the parts of a repository refer to each other. hotdesk follows such a reference
only if the other side refers back, which a folder out of the agent's reach does not do. Otherwise, the user has to add
the Git data. A folder that is replaced while a VM starts is not followed either. Some exceptions remain:

- **The project is found by its `.git`.** Without it, a repository further out becomes the project. hotdesk notices this
  for worktrees and submodules of that repository, but only as a protection against accidents: an agent can hide it.
  Independent repositories inside each other are not noticed.
- **Shared Git data can claim to have a main worktree.** The next VM can then read the folder around it, but not write
  to it.
- **An added folder may lead through a link that an agent can change.** With an option, hotdesk says where it leads. In
  the configuration, it is an error, because the file stays the same while an agent can change the link at any time.

### Known problem

On a Mac, clones that share files with another repository can cause trouble. A plain `git clone` of a local repository
uses hard links. In an experiment, Git in the VM sometimes failed with "Permission denied" in such a clone, apparently
while a program on the Mac read the other repository. The cause is not proven. `git clone --no-hardlinks` avoids it.

## The end of a session

When the program in the VM has ended, hotdesk makes sure that the project's files are stored, [saves](storage.md) what
later sessions get again, and cleans up. Usually, nobody notices that. If it takes longer, the same rule applies to all
of it:

- **The first Ctrl-C only shows a message:** what hotdesk is doing, and what is lost by quitting now.
- **The next one forces the exit** after a short moment, whatever hotdesk is doing, even if it hangs.
- **A forced exit leaves no VM behind**, does not damage what was saved before, and says what was lost.
- **Only a new decision counts**, not repeated signals right after the message, a key that is still held, or the signal
  that has ended the session.
- **Other requests to stop count like Ctrl-C**, except for closing the window. It ends the session, but forces nothing.
- **The exit status tells that there was a signal**, also if everything was finished after the message.
- **Every new step follows the same rule.** It says what it does and what is lost by quitting, and can be stopped at any
  moment without damaging what was saved before.

During the session, Ctrl-C belongs to the program in the VM. While a VM starts, one is enough.

**Sometimes, the operating system cannot end the process of a VM**, even if it is killed. hotdesk waits for a while, says
which process it is, and goes on without it. Caches that were not saved by then are lost. A later start removes the files
of the VM once the process is gone. After a restart of the computer, another program can have the same process ID.
hotdesk leaves it alone, and `hotdesk doctor` says which folder the user can delete.

## Terminal

The session behaves like a local one: colours, resizing, Ctrl-C, clipboard and piped input work, and the exit status is
passed on.

- **If input or output is not a terminal**, the program in the VM does not get one either, so that data passes through
  unchanged.
- **A program that suspends itself continues at once**, as some do after Ctrl-Z, because there is no shell to return to.

## Platforms

hotdesk behaves the same on both, except for what is listed here.

### macOS

- **Uses Apple's Virtualization framework** through an existing, small command-line tool, so hotdesk does not bring its
  own hypervisor.
- **Only Apple silicon is supported.**
- **After the host slept, the VM's clock is corrected.**

### Linux

- **Uses KVM through Cloud Hypervisor**, which hotdesk brings along. There is no choice of another one. It has to support
  shared folders, and to keep each VM's connections to the host apart. With the usual way of QEMU, a VM could reach
  servers of the host that only trust the host itself. See the [findings](../docs/nested-vm-findings.md).
- **No administrator is needed**, only access to KVM. If that is missing, hotdesk says why no VM can start.
- **Saving a disk can take as long as copying it**, for example with a prepared dev shell or a cache. It takes no time
  where the file system can clone files.
- **Nothing survives hotdesk.** If it is killed, its VM ends at once, and not only with the next start.
- **The program that shares a folder cannot read or change the user's other files**, even if root in the VM sends it
  requests that no normal system would. Linux itself refuses them. Only an agent that took over this program could still
  see that other files exist, and change their permissions. This needs Linux 6.2 or newer with Landlock. Without it,
  hotdesk refuses to start.
- **If sharing a folder fails, the session ends** with a message, because programs would wait for their files forever.
- **hotdesk works inside a hotdesk VM** if that has [KVM](extensions.md#kvm). The start is only fast if the outer VM can
  give out its memory in large pieces, for which its system has to be set up.
- **Programs with the set-uid bit** can be created in a writable folder, unlike on a Mac. They belong to the user,
  so another user of the host who can reach and start one would get the user's rights.
- **If the host sleeps while a VM runs**, nobody corrects the VM's clock afterwards.
- **Only ARM so far.** Nothing in the design depends on it, but the package for x86 is missing.

## Later

- A warning if the VMs that run could together use more memory than the computer has
