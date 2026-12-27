# Installing agents

**The download is planned, not yet implemented.** Until it is built, sessions without a Nix package use the agent
in the [VM image](../vm/image.md), whose version only changes with the image.

New versions of an agent appear every few days, far more often than the rest of the VM should change. hotdesk
therefore installs agents separately from the image. An agent comes from one of two places: hotdesk downloads
it, or you provide a Nix package.

## Download

Without any configuration, hotdesk downloads the latest version from the agent's vendor. It looks for a new
version at most once a day, in the background, and the next session uses it. Running sessions keep the version
they started with. Without internet access, the installed version keeps working.

A [profile](../configuration/profiles.md) can choose a release channel or an exact version:

```toml
[profiles.claude]
version = "stable"
```

`version` accepts `latest`, `stable`, or a version number such as `2.1.355`. An exact version is never
updated. It is also the way back if a new version causes problems.

hotdesk checks that a download really comes from the vendor before it uses it.

## Nix package

A profile can name a package in the host's Nix store instead:

```toml
[profiles.claude]
package = "/nix/store/3rl8b4wzp5jx9ykq2vfn7d6ihs1ma0cg-claude-code-2.1.355"
```

hotdesk then uses exactly this package and never downloads or updates the agent. The
[Home Manager module](../configuration/home-manager.md#claude-code) writes this setting for you.

The package must be built for Linux and for the processor of the VM, even if the host is a Mac. Anything else
is an error, which [`hotdesk doctor`](../cli/doctor.md) also reports. The VM receives the package and what it
depends on, but cannot see the rest of the host's Nix store.

The first session with a new package takes a little longer, because hotdesk prepares it for VMs. Later sessions
reuse the result. It is deleted once it has not been used for a while.

## Choosing one

A profile cannot set both `version` and `package`. Profiles inherit the choice, so setting it for `claude` is
enough for all profiles based on it. A profile that sets one of them replaces what it inherits. A
[project file](../configuration/overview.md#project-file) cannot set either.

## Protection against agents

An agent can change its own copy during a session, but neither the installed version on the host nor what later
sessions start with. Installing an agent never runs its programs on the host.

## Later

- Agents that consist of more than a single program and need an installation inside a VM
