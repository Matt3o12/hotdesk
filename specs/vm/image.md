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

macOS cannot build the Linux image natively. Mac users get it from the [binary cache](#binary-cache), or need a Linux
remote builder. The flake exposes the image and [kernel](kernel.md) as separate packages for this purpose.

Set `HOTDESK_IMAGE` to test or override the VM image. hotdesk does not update such an image.

## Binary cache

Nobody has to build hotdesk, its kernel, and its image themselves. A public binary cache has them for all supported
platforms. Nix uses it once it is in your Nix configuration, for example with NixOS or nix-darwin:

```nix
nix.settings = {
  extra-substituters = [ "https://hotdesk.cachix.org" ];
  extra-trusted-public-keys = [
    "hotdesk.cachix.org-1:5KpeXsWA4+eoxAwQ7vKa3hTHja4mXcK8RhrNiG1LB3o="
  ];
};
```

Activate this before you add hotdesk to your configuration. If both come in the same step, Nix does not use the cache yet and
starts to build. On a Mac without a Linux builder, it then fails because it needs an `aarch64-linux` system.

Without NixOS or nix-darwin, add the same to `/etc/nix/nix.conf` and restart the Nix daemon:

```
extra-substituters = https://hotdesk.cachix.org
extra-trusted-public-keys = hotdesk.cachix.org-1:5KpeXsWA4+eoxAwQ7vKa3hTHja4mXcK8RhrNiG1LB3o=
```

In the configuration of a single user, which is also what Home Manager writes, Nix ignores them unless the system trusts that
user.

- **The cache is for versions of `stable`**, which get there after [all tests](../testing.md) have passed. Do not expect those of
  `main`.
- **Do not set `inputs.nixpkgs.follows`** for hotdesk. With another nixpkgs, the kernel and the image are different ones. The
  cache is then useless, Nix builds everything itself, and nobody has tested the result.
- **The space is limited** and enough for about seven versions. After that, those that nobody has used for the longest time
  disappear. Nix then builds them itself, so update hotdesk now and then.

With the key, you trust everything that is signed with it. Cachix, which hosts the cache, keeps the signing key, and hotdesk's
repository on GitHub decides what is uploaded. A pull request cannot upload anything by itself. What is uploaded was built for this purpose
from the source, and is not what the tests have left behind.

A maintainer can also start an upload by hand, without the tests. For any other branch than `stable`, the owner of the repository
has to approve it first. So the cache can contain a version that was never in `stable`, for example from a trial of the upload. It
is signed with the same key and stays until the space is needed. You only get it if you install exactly that version.
