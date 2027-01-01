# Platforms

hotdesk supports Apple silicon Macs, and Linux machines with ARM64 or x86_64 processors. Behaviour is identical on
all of them except where noted below. A VM always has the same processor architecture as its host.
Programs for 32-bit processors do not run in the VM.

If hotdesk is killed abruptly, its VM ends at once. If macOS does not react, this can take about five seconds.

## macOS

VMs run on Apple's Virtualization framework.

On macOS, each VM belongs to a small helper program that hotdesk starts, not to hotdesk itself. This way, a VM is a
process on both platforms, and hotdesk can always end it, even if it no longer answers. A fault in the code that
drives the VM ends only that session's VM, and hotdesk can still save what is left to save.

The helper ends when hotdesk does, so no VM outlives its session. hotdesk only keeps or copies a VM's disk once the
system has let go of it. The helper is not a security boundary: it runs with the same rights as hotdesk.

Running the VM inside hotdesk was considered. Linux needs a separate process anyway, so it would only add a second
way to start and stop VMs.

If the Mac sleeps while a VM is running, the VM's clock is resynchronized on wake.

A VM on macOS [does not return memory](../vm/overview.md#giving-memory-back) to the host while it runs.

## Linux

VMs run on KVM with Cloud Hypervisor, bundled by hotdesk. Other hypervisors are not supported. QEMU was
[evaluated](../../docs/nested-vm-findings.md), but in its standard setup a VM could reach host services that
trust localhost connections.

The user needs access to `/dev/kvm`, but does not need root. Linux 6.2 or newer with Landlock enabled is
required; hotdesk refuses to start without it.

- Saving a cache or prepared dev shell takes as long as a full copy unless the host filesystem supports
  reflink cloning.
- If the host sleeps while a VM is running, the VM's clock drifts and is not resynchronized.
- If a mounted folder becomes unavailable, the session exits with an error.

hotdesk also runs inside a hotdesk VM with [KVM](../extensions/kvm.md) enabled. Nested VMs only start quickly
when the outer host uses huge pages for memory.

On x86_64, hotdesk has only been tested with AMD processors so far. Those from Intel should work too.

### Many worktrees

To mount [many other worktrees](mounts.md#other-worktrees) within the VM's mount limit, hotdesk groups them into
a single private view visible only to the process serving them to the VM. This needs no root, but the system must
let normal users create such a private view (a user namespace). Some distributions restrict this by default,
including Ubuntu 24.04 and newer.

When user namespaces are restricted, hotdesk falls back to mounting only the 10 most recently used worktrees;
everything else works as usual. [`hotdesk doctor`](../cli/doctor.md) reports the restriction. hotdesk does not
suggest lifting it, since it protects the whole system.

If you start hotdesk as root, it cannot show worktrees in folders that only another user or group may enter, and the
start fails.

### Safety

The process serving mounted folders to the VM is sandboxed by the Linux kernel (Landlock) so it cannot read or
modify other host files, even if compromised by malicious guest requests. An attacker who fully takes over that
process could still probe whether other paths exist and alter their permissions.

A single sandboxed process serves all other worktrees together, with read-only access to all of them.

On Linux, an agent can create setuid binaries inside a writable mounted folder (which macOS prevents). Another
local user on the host who can reach and execute such a binary would gain the host user's privileges.
