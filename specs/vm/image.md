# Image

The image is the system inside the VM. It is a small Debian with what every session needs: basic command-line
tools, Git, Nix and the agent.

[Docker](../extensions/docker.md) is in it as well, because it needs system services that a dev shell cannot
provide. It is switched off until the configuration asks for it.

The image contains no credentials and nothing that is specific to a user.

## Why Debian

Agents know Debian best. Programs are in the usual places, downloaded programs run, and packages are installed
as documented. This matters most for projects without a dev shell.

NixOS starts [equally fast](../../docs/boot-time-findings.md) and would be easier to configure. But what users
mostly want to configure is their own environment, which is
[possible on Debian](../host-configuration/overview.md#later) too. hotdesk needs little from the system, so
this choice can be changed later.

## More packages

`apt` installs more Debian packages, which last until the session ends. They come from the same day as the
image, so that they fit it.

## Building it

Nix builds the image like a normal package. All Debian packages are from one fixed day, so the result does not
depend on when it is built. Security updates only arrive when hotdesk moves to a later day.

A Mac cannot build the image itself, and there is no public binary cache for it yet. It needs a Linux builder,
or a cache that is filled by the user's own CI. The flake has the image and the [kernel](kernel.md) as
separate packages for this.

The variable `HOTDESK_IMAGE` names another image.

## Later

- A public binary cache
- Updating the agent without building the image again
