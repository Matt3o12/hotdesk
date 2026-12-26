# Kernel

hotdesk brings its own small Linux kernel, because nothing else influences the start time
[as much](../../docs/boot-time-findings.md). The usual kernels support all kinds of hardware, and a VM needs
almost none of it.

Everything is built in, and there are no modules that could be loaded later. This makes the start faster. In
return, a missing feature needs a new kernel and cannot be added in a session.

It supports what the [platforms](platforms.md) and the [extensions](../extensions/overview.md) need.

The source comes from nixpkgs, so security fixes arrive with a normal update. The configuration is our own,
and has to be checked for each new series of the kernel. It is built and cached
[like the image](image.md#building-it).

The variable `HOTDESK_KERNEL` names another kernel.

## Later

- A test that fails if VMs start slower than before
