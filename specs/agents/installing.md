# Installing agents

**Planned, not yet implemented.** Until it is built, the agent is part of the [VM image](../vm/image.md), and
every new version needs a new image.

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
package = "/nix/store/…-claude-code-2.1.355"
```

hotdesk then uses exactly this package and never downloads or updates the agent. The
[Home Manager module](../configuration/home-manager.md#claude-code) writes this setting for you.

The package must be built for Linux and for the processor of the VM, even if the host is a Mac. Anything else
is an error, which [`hotdesk doctor`](../cli/doctor.md) also reports. The VM receives the package and what it
depends on, but cannot see the rest of the host's Nix store.

## Choosing one

A profile cannot set both `version` and `package`. Profiles inherit the choice, so setting it for `claude` is
enough for all profiles based on it. A profile that sets one of them replaces what it inherits. A
[project file](../configuration/overview.md#project-file) cannot set either.

## Protection against agents

An agent can change its own copy during a session, but neither the installed version on the host nor what later
sessions start with. Installing an agent never runs its programs on the host.

## Later

- Agents that consist of more than a single program and need an installation inside a VM
