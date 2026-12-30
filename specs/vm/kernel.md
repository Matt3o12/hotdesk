# Kernel

hotdesk ships its own minimal Linux kernel because kernel initialization dominates VM
[startup time](../../docs/boot-time-findings.md). General-purpose distribution kernels carry drivers for
hundreds of hardware devices that a VM never uses.

Everything needed is compiled directly into the kernel with no loadable modules, keeping boot times short. The
trade-off is that missing kernel features cannot be loaded dynamically at runtime and require a kernel rebuild.

The kernel enables only what the supported [platforms](platforms.md) and
[extensions](../extensions/overview.md) require, and what common programs expect.

Protection against processor flaws such as Meltdown and Spectre is on, as in a standard Linux kernel, even if it costs
some speed.

The kernel also makes it harder to attack itself and the programs in the VM. The agent can become root anyway, but a
browser that it uses must be able to keep websites inside its own sandbox. Protection that costs too much speed is
left out.

Kernel sources come from nixpkgs, so security patches arrive with
[new versions of hotdesk](../updates.md#new-versions-of-hotdesk). hotdesk maintains a
kernel configuration for each processor architecture and one small patch, which works around
[a limit on Macs](../extensions/kvm.md#limits) and is only used on ARM64. The kernel is built and cached
[just like the image](image.md#building-it).

Set `HOTDESK_KERNEL` to test or override the kernel.

## Later

- A benchmark check that fails if VM startup time regresses
