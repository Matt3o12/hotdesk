# VM image

The system inside the VM is a small Debian.

## Why Debian

NixOS starts equally fast, so speed did not decide this. Debian is what agents know best:
programs are in the usual places, downloaded binaries run, and the package manager works
as documented. This matters most for projects without a dev shell. The drawback is that
we build and tune the system ourselves instead of describing it as a NixOS configuration.

NixOS would make it easier to configure the system with modules. What users mostly want to
configure is their own environment, and Home Manager can do that on Debian too, see
[host-configuration](host-configuration.md#personal-layer).

The runtime only depends on an image, a kernel and a way to connect, so this choice can be
changed later.

## Building it

- **Nix builds the image** as a normal package, on Linux, without needing a VM.
- **All Debian packages are pinned** to a dated archive. Updating them is a deliberate
  change.
- **apt in the VM uses the same archive**, so further packages fit those of the image. The archive with
  Debian's security updates is a part of it, from the same day. The packages in the image itself are
  those of the last stable release and do not have these updates yet. apt checks all signatures, but
  accepts that the lists are old.
- **The kernel, Nix and the agent come from Nix**, not from Debian.
- **hotdesk has no binary cache of its own.** Macs cannot build the image themselves, so they
  need either a Linux builder or a cache. A flake that uses hotdesk can build the image in
  its own CI and cache it there.
- **A cached image only matches if the inputs are the same.** The machine that uses it must
  resolve hotdesk and its inputs to the same versions as the CI that built it.
- **The image and the kernel are packages of their own**, so that another flake's CI can build
  them without the command for macOS.
- **The user can point hotdesk at another image.**

## Contents

- **What every session needs:** a tuned system, basic command-line tools, Git, Nix and the
  agent.
- **What needs system services or special rights**, because a dev shell cannot provide it.
  It is switched off until the configuration asks for it. The first example is a
  [container engine](extensions.md#containers), which comes with a later milestone.

Tools for a language or a project belong in the project's dev shell.

The image holds no credentials and nothing specific to a user.

## Connection to the host

- **The host logs in over a direct channel to the VM**, not over a network. Nothing else can
  open it, so there is no password and no key to manage. Nothing else in the VM can be reached from
  outside.
- **The agent works as a normal user** who may become administrator at any time. It is the
  same user for everyone: the owner of a shared folder's files is always whoever looks at
  them in the VM, so the user does not have to match the one on the host.
- **The VM says when it is ready**, and what is not needed for that starts afterwards.
- **The host can correct the clock**, which stops while the host sleeps.

## Later

- A public binary cache
- Updating the agent without rebuilding the image
- An image for x86
