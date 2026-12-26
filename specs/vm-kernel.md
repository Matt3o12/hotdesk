# VM kernel

hotdesk ships its own small Linux kernel, because nothing else influences the start time as much, see the
[findings](../docs/boot-time-findings.md). Stock kernels are built for all kinds of hardware, and a VM needs almost none
of that.

## Decisions

- **Everything is built in.** There are no loadable modules and no initial RAM disk, so VMs start faster. In return, a
  missing feature means a new kernel, and nobody can add it during a session.
- **The configuration is our own**, and we have to check it for each new kernel series.
- **Source and patches come from nixpkgs**, so security fixes arrive with a normal update.
- **All images share it.** It is a package of its own, so changing the image does not rebuild it. It is built and cached
  [like the image](vm-image.md#building-it).
- **The user can point hotdesk at another kernel** with the variable `HOTDESK_KERNEL`.

## What it must support

- The virtual devices of every supported platform
- Shared folders, and connections to the host without a network card
- A tunnel for programs that ignore [proxy settings](networking.md)
- What systemd and sandboxed programs expect
- What the [extensions](extensions.md) need: containers, VMs inside of the VM, and programs for another processor

## Later

- A test that fails if VMs start slower than before
