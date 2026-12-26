# Platforms

hotdesk runs on Macs with Apple silicon, and on ARM computers with Linux. It behaves the same on both, except
for what is listed here. x86 is missing so far, but nothing in the design prevents it.

## macOS

VMs use Apple's Virtualization framework.

If the Mac sleeps while a VM runs, the clock of the VM is corrected afterwards.

## Linux

VMs use KVM and Cloud Hypervisor, which hotdesk brings along. Other hypervisors are not supported. With the
usual way of QEMU, a VM could reach servers of the host that only trust the host itself, see the
[findings](../../docs/nested-vm-findings.md).

The user needs access to KVM but does not have to be root. Linux 6.2 or newer with Landlock is required, and
hotdesk refuses to start without it.

- Saving a cache or a dev shell can take as long as copying it, unless the file system can clone files.
- If hotdesk is killed, its VM ends at once.
- If the host sleeps while a VM runs, the clock of the VM is wrong afterwards.
- If a mounted folder stops working, the session ends with a message.

hotdesk also works inside a VM of hotdesk that has [KVM](../extensions/kvm.md). The start is only fast there
if the outer system is set up to give out memory in large pieces.

### Safety

The program that gives the VM access to a mounted folder cannot read or change other files of the user, even
if an attacker in the VM sends it unusual requests. Linux itself enforces this. An attacker who takes over
this program could still see that other files exist, and change their permissions.

An agent can create programs with the set-uid bit in a writable folder, which is not possible on a Mac.
Another user of the host who can reach and start such a program gets the rights of the user.
