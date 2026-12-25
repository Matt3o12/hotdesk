# VM kernel

hotdesk ships its own small Linux kernel. The kernel has more influence on the start time
than anything else, including the choice of distribution. Stock kernels are built for all
kinds of hardware, and a VM needs almost none of that.

## Decisions

- **Source and patches come from nixpkgs**, so security fixes arrive with a normal update.
- **The configuration is our own.** It started from one made for lightweight VMs.
- **Everything is built in.** There are no loadable modules and no initial RAM disk.
- **It is shared by all images** and built separately, so changing the image does not
  rebuild the kernel.

## What it must support

- The virtual devices of every supported platform
- Shared folders, and connections to the host without a network card
- A network tunnel, for programs that ignore proxy settings
- What systemd and sandboxed programs expect
- Containers, although they come late
- VMs inside of the VM, for the extension [kvm](extensions.md#kvm). They only work if the host allows it.

## Cost

We maintain a kernel configuration. It has to be regenerated and checked for each new
kernel series, and a missing feature means a rebuild rather than loading a module. In
return, VMs start noticeably faster.

## Later

- A configuration for x86
- An automated check for start time and required features
