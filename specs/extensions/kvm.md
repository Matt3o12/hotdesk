# KVM

With this extension, programs in the VM can run VMs of their own, for example to work on hotdesk itself.

```toml
[kvm]
enable = true   # default: false
require = true  # default. With false, a session without KVM is possible
```

`hotdesk --kvm claude` switches it on for one session.

It is off by default because it makes the start slightly slower and exposes more of the host. The agent can
then reach the host's code for VMs in VMs.

hotdesk does not install a hypervisor. Projects need different ones, so it comes from the project's
[dev shell](../dev-shells/overview.md).

## Requirements

A Mac needs an M3 chip or newer and macOS 15 or newer. On Linux, the processor and the kernel have to support
it, which few ARM computers do. A VM of hotdesk cannot pass it on to a VM inside of it.
