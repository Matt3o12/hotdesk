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

## Mounts

_Milestone "Mounts"._ Before it, a VM sees nothing of the host.

- The project appears in the VM at the same absolute path as on the host. Paths in
  messages, Git metadata and session history therefore match on both sides.
- If the repository has several Git worktrees, its shared Git data is mounted too, and **the
  other worktrees are mounted read-only**. Otherwise they would look deleted from inside the
  VM, and Git's cleanup would remove them from the repository. The agent can also use them for
  reference. This includes files that Git ignores, so the user can switch it off.
- The user can add further folders. If one is a linked Git worktree, its shared Git data
  is mounted as well, so that Git works there.
- **Read-only folders are enforced by the host.** Even root in the VM cannot write to them.
  A platform that cannot guarantee this must refuse a read-only mount.

## Terminal

The session behaves like a local one: colours, resizing, Ctrl-C, clipboard and piped
input work, and the exit status is passed on. If input or output is not a terminal, the program
in the VM does not get one either, so that data passes through unchanged. The user can also open a plain shell in the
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

Rough idea, not designed yet:

- KVM with an established hypervisor. It must support shared folders, which rules out
  those built only for disks and network cards.
- Clones come from the file system where it supports them, otherwise from disk images
  with a backing file.
- The same image and the same behaviour as on macOS, for both ARM and x86.
