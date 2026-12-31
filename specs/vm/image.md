# Image

The VM image is a minimal Debian root filesystem containing what every session needs: standard CLI utilities,
Git, and Nix. It also has Python and common command-line tools for the agent's own use. The languages and build
tools of a project belong in its [dev shell](../dev-shells/overview.md) instead, whose programs take precedence.

[Docker](../extensions/docker.md) is included in the image as well, since it requires system services that a
dev shell cannot provide. It remains disabled unless enabled in configuration or on the command line.

The image contains no agent. hotdesk [installs agents separately](../agents/installing.md), because new versions
appear far more often than the rest of the VM needs to change.

The image contains no credentials and nothing user-specific.

## Why Debian

Coding agents are most familiar with Debian: tools live in standard paths, prebuilt binaries run out of the
box, and `apt` works as documented. This matters especially for projects without a Nix dev shell.

NixOS boots [just as fast](../../docs/boot-time-findings.md) and is easier to configure declaratively, but what
users usually want to customize is their personal environment—which can also be layered
[on top of Debian](../host-configuration/overview.md#later). Because hotdesk expects very little from the guest
OS, this choice can be revisited later.

## More packages

`apt` can install additional Debian packages during a session, lasting until the VM exits. Most come from the
same date as the image, so their versions fit those of the system. Security updates come from Debian's normal
servers and are always current. A browser from `apt` is therefore a recent one, even if hotdesk is not.

## Building it

Nix builds the image as a normal package, pinning all Debian packages to a fixed snapshot date for reproducible
builds. In a checkout of hotdesk, `nix run .#update` moves nixpkgs and this date forward. It only accepts packages that
Debian has signed, leaves the date alone if no package of the image has changed, and says what is new.

The date advances with new versions of hotdesk, and between them, hotdesk
[installs security updates itself](../updates.md#the-system-of-the-vms). Prepared
[dev shells](../dev-shells/storing.md) remain usable across image updates.

The image does not depend on the computer that builds it. In particular, no file has an access control list (ACL), which
could keep the agent from starting a program. The build fails if there is one.

macOS cannot build the Linux image natively, and no public binary cache exists yet. Until one is available,
macOS users need either a Linux remote builder or a private binary cache populated by their own builds or CI.
The flake exposes the image and [kernel](kernel.md) as separate packages for this purpose.

Set `HOTDESK_IMAGE` to test or override the VM image. hotdesk does not update such an image.

## Later

- A public binary cache for prebuilt images and kernels
