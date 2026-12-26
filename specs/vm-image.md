# VM image

The system inside the VM is a small Debian.

## Why Debian

Debian is what agents know best: programs are in the usual places, downloaded binaries run, and the package manager
works as documented. This matters most for projects without a dev shell. The drawback is that we build and tune the
system ourselves.

NixOS starts equally fast, see the [findings](../docs/boot-time-findings.md), and would make it easier to configure the
system with modules. What users mostly want to configure is their own environment, and Home Manager could do that on
Debian too, see [host-configuration](host-configuration.md#personal-layer).

hotdesk needs little from the system in the VM, so this choice can be changed later.

## Contents

- **What every session needs:** basic command-line tools, Git, Nix and the agent.
- **What needs system services or special rights**, because a dev shell cannot provide it. It is switched off until the
  configuration asks for it. So far, this is only [Docker](extensions.md#docker).

Tools for a language or a project belong in the project's [dev shell](dev-shells.md).

The image holds no credentials and nothing specific to a user.

## In the VM

- **The agent works as a normal user who may become administrator** at any time, without a password. The VM is the
  boundary, not the user in it.
- **This user is the same for everyone**, and does not have to match the one on the host. The agent can use the files in
  shared folders as if they were its own.
- **More Debian packages can be installed with apt**, and last until the session ends. They come from the same day as
  the image, so that they fit it.
- **Only the user who started hotdesk can log in from outside.** This does not use a network, so there is no password and
  no key to manage. The only other way in are [forwarded ports](networking.md#port-forwarding).

## Building it

- **Nix builds the image** as a normal package. This needs Linux, but no VM.
- **The result does not depend on the day of the build.** All Debian packages are pinned to one day, with the security
  updates until then. Later ones only arrive when we change the date, which is a deliberate step.
- **There is no public binary cache with hotdesk's own packages.** Macs cannot build the image themselves, so they need
  either a Linux builder or a cache. A flake that uses hotdesk can build the image in its own CI and cache it there. The
  image and the kernel are packages of their own for this, which do not need the command for macOS.
- **A cached image is only found if the inputs are the same.** The computer that uses it must resolve hotdesk and its
  inputs to the same versions as the CI that built it.
- **The user can point hotdesk at another image** with the variable `HOTDESK_IMAGE`.

## Later

- A public binary cache
- Updating the agent without rebuilding the image
