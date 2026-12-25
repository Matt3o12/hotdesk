# Nested VM findings

What we learned from an experiment in December 2026, before hotdesk ran on Linux. This is a
record of that experiment and is not updated. The [specs](../specs/overview.md) describe
hotdesk itself.

**A hotdesk VM can start another one in 0.6 s, if the memory comes in huge pages.** Without
them, it takes 17 s.

The outer VM ran on an M5 Max with 64 GB, with vfkit and nested virtualization. It had 8 CPUs
and 10 GB unless noted, and Linux 6.18. The inner VMs used hotdesk's own image, 4 CPUs and
1 GB. All times are medians in milliseconds, until the first command over SSH has ended.

## Start time

| Inner VM                                     | Time    |
| -------------------------------------------- | ------- |
| Cloud Hypervisor, 4 KB pages                 | 17255   |
| QEMU, 4 KB pages                             | 17677   |
| **Cloud Hypervisor, transparent huge pages** | **584** |
| Cloud Hypervisor, reserved huge pages        | 602     |
| QEMU, reserved huge pages                    | 603     |

- The time probably goes into memory faults, which pass through two levels. We conclude this
  from the effect of the page size and have not profiled it.
- The outer VM has to allow transparent huge pages for shared memory as well, because
  virtiofsd needs that kind.
- Nothing else is worth it: more CPUs, more memory, filling the memory in advance or waiting
  for interrupts in a loop changed little.
- Five VMs at once took 1463 ms, or about 1200 ms if the outer VM had 18 CPUs.
- On the Mac, nested virtualization makes the start of the outer VM 55 ms slower (416 instead
  of 360 ms). KVM and huge pages in the kernel cost no time, and 1 MB of size.

## Work in the inner VM

| Work                                    | Outer VM | Inner, huge pages | Inner, 4 KB pages |
| --------------------------------------- | -------- | ----------------- | ----------------- |
| SHA-256 of 1 GB                         | 347      | 352               | 385               |
| 3 GB through a pipe                     | 1485     | 3143              | 3179              |
| Start 1500 processes, one after another | 248      | 381               | 1629              |
| Git: add and commit                     | 629      | 608               | 2848              |

## Cloud Hypervisor or QEMU

| Question                        | Cloud Hypervisor         | QEMU                                     |
| ------------------------------- | ------------------------ | ---------------------------------------- |
| Size with all it needs          | 74 MB                    | 1566 MB, or 160 MB in a build of our own |
| Huge pages for shared memory    | transparent              | only reserved ones, which needs root     |
| Connections between VM and host | Unix sockets for each VM | numbers that the whole host shares       |
| VM reaches other vsock servers  | no                       | **yes**                                  |
| Needs, without root             | access to KVM            | access to KVM and to vhost-vsock         |

The fourth line decided it. The outer VM's SSH server also listens on vsock, and an inner QEMU
VM got a root shell in the outer VM through it.

Both could use a disk that only contains the changes to another one, and both can end one
direction of a connection while the other goes on.

## Shared folders

One virtiofsd for each writable or read-only folder, run by a normal user:

- Files that root creates in the VM belong to the user if virtiofsd translates the IDs.
- Root in the VM could not write to a read-only folder, or change how it is mounted.
- It can share a folder that is already open, even if its path has been replaced since. This only
  works without virtiofsd's own sandbox.
- It is ready after 5 ms and takes about 4 MB of memory. With 20 folders, the first command had
  ended after 983 ms.
- virtiofsd ends together with the hypervisor, but not if the hypervisor never connects to it.
- As root, "Stale file handle" errors appeared for folders that the outer VM shares with the Mac. As a
  normal user, they never did.

## Not tested

- x86
- Linux that runs directly on a computer, instead of in a VM
- QEMU with a vsock server outside of the kernel
