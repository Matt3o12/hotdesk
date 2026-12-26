# Platforms

hotdesk supports Apple silicon Macs and ARM64 Linux machines. Behaviour is identical on both platforms except
where noted below. x86_64 is not yet supported, though nothing in the architecture prevents adding it.

## macOS

VMs run on Apple's Virtualization framework.

If the Mac sleeps while a VM is running, the VM's clock is resynchronized on wake.

## Linux

VMs run on KVM with Cloud Hypervisor, bundled by hotdesk. Other hypervisors are not supported. QEMU was
[evaluated](../../docs/nested-vm-findings.md), but in its standard setup a VM could reach host services that
trust localhost connections.

The user needs access to `/dev/kvm`, but does not need root. Linux 6.2 or newer with Landlock enabled is
required; hotdesk refuses to start without it.

- Saving a cache or prepared dev shell takes as long as a full copy unless the host filesystem supports
  reflink cloning.
- If hotdesk is killed abruptly, its VM terminates immediately.
- If the host sleeps while a VM is running, the VM's clock drifts and is not resynchronized.
- If a mounted folder becomes unavailable, the session exits with an error.

hotdesk also runs inside a hotdesk VM with [KVM](../extensions/kvm.md) enabled. Nested VMs only start quickly
when the outer host uses huge pages for memory.

### Safety

The process serving mounted folders to the VM is sandboxed by the Linux kernel (Landlock) so it cannot read or
modify other host files, even if compromised by malicious guest requests. An attacker who fully takes over that
process could still probe whether other paths exist and alter their permissions.

On Linux, an agent can create setuid binaries inside a writable mounted folder (which macOS prevents). Another
local user on the host who can reach and execute such a binary would gain the host user's privileges.
