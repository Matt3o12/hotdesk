# KVM

With the KVM extension enabled, programs inside the VM can run nested VMs of their own. This is useful for
projects whose tests boot VMs—for example, OS images, emulators, or hotdesk itself.

```toml
[kvm]
enable = true   # default: false
require = true  # default; set to false to allow starting without KVM
```

Pass `--kvm` (`hotdesk --kvm claude`) to enable it for a single session.

KVM is off by default because it adds slight startup overhead and exposes more of the host's virtualization
stack (nested virtualization) to the agent.

hotdesk does not bundle a hypervisor inside the VM; projects bring the hypervisor they need through their
[dev shell](../dev-shells/overview.md).

## Requirements

On macOS, nested virtualization requires Apple silicon M3 or newer and macOS 15 or newer. On Linux, both the
CPU and host kernel must support nested virtualization. Most x86_64 machines do, but few ARM ones. Only VMs
directly inside a hotdesk VM are supported.

## Limits

All VMs on a Mac that run VMs of their own share a limited resource, including those of other programs. If it is
used up, macOS ends one of them without a warning, and what is not stored yet is lost. hotdesk's VMs need little of
it, so several sessions can run VMs at the same time. It can still happen with many such sessions, or next to other
programs that run nested VMs.
