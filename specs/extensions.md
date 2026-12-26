# Extensions

_Milestone "Extensions"._

An extension bundles what is needed to support a tool, so that a project can switch it on
with one setting instead of repeating the details. Extensions are part of hotdesk. They
are not loaded at run time, and there is no public plugin interface.

An extension produces the same generic rules as the built-in sections, see
[host-configuration](host-configuration.md), and adds storage and services.

## What one may do

- Add mounts, files, environment variables and storage
- Start or change something in the VM before the agent starts
- Ask the host for an ability of the VM that is usually off
- Run a service on the host for as long as it is needed
- Finish its work at the end of a session, before the VM is deleted

An extension is off unless the configuration enables it, and it has its own section there. The only exception is
[Nix](#nix), which is a part of every VM. Apart from preparing the VM and asking for such an ability, an extension
cannot do anything that the rest of the configuration could not grant. The interface grows with the extensions that
exist, and is not designed in advance.

**Every extension that can be switched on also has an option with the name of its section**, such as `--kvm` for
`[kvm]`. It does the same as `enable = true`, but only for one session, and wins over the configuration. All other
settings of the section still count. There is no option that switches an extension off.

## Nix

_Milestone "Nix builds"._ Nix does more in a VM than provide the [dev shell](dev-shells.md): agents also build and check
projects with it. This extension keeps the results, and lets Nix use the binary caches of the user.

```toml
[nix.caches.work]
url = "https://cache.example.org/main"
public-keys = ["main:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="]
```

- **It is always on**, and has neither `enable` nor an option.
- **What a session builds is kept for the next one**, without any setting. See [storage](storage.md#nix-builds).
- **Every binary cache has a name**, like all entries in the [configuration](configuration.md#a-project). A project can
  therefore add one to those of the global file, or switch one off. The public cache of Nix is always there.
- **hotdesk does not take over the host's settings for Nix.** They can contain logins, and caches that only work there.
- **They are for all VMs**, also for the one that prepares a dev shell, where they save the most time. A change does not
  prepare a shell again, and applies to the next session.
- **Each one needs its public keys.** Nix ignores what is not signed with one of them.
- **Sessions only read from them.** hotdesk uploads nothing, because a changed result would otherwise reach every
  computer that trusts the cache.
- **If a cache cannot be reached or refuses the login, Nix goes on without it.** It may then build for a long time what
  it could have downloaded.

**Logins** come with the milestone "Network sandbox". Until then, only caches without one work, and `login` is an error
that says so.

```toml
[nix.caches.private]
url = "https://cache.example.org/private"
public-keys = ["private:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="]
login = { file = "~/.secrets/nix-cache" }
```

- **`login` names a file of the host with the secret.** The proxy on the host reads it and adds it to the requests, so no
  VM ever sees it, not even in Nix's own settings. See [networking](networking.md#logins).
- **It should only allow reading.** The agent cannot see the secret, but can use the cache with it. The same goes for a
  flake while its shell is prepared.

## KVM

With this extension, programs in the VM can run VMs of their own, for example to work on hotdesk itself.
`--kvm` switches it on for one session.

```toml
[kvm]
enable = true   # default: false
require = true  # default. With false, a session without KVM is possible
```

- **It gives the agent access to KVM** and prepares the VM's memory so that VMs in it start fast.
- **It is off by default**, because the start takes slightly longer with it. Without it, a VM is the same as
  before and has no KVM.
- **It exposes more of the host.** The agent can reach the host's code for nested virtualization, which is out
  of reach otherwise.
- **Not every computer can do this.** A Mac needs an M3 chip or a newer one, and macOS 15 or newer. On Linux, the
  processor and the kernel have to support it, which few ARM computers do. A hotdesk VM cannot pass it on to VMs
  in it. hotdesk finds this out before it prepares anything, and says what is missing. By default, it refuses to start then. With
  `require = false`, it warns and goes on without KVM.
- **hotdesk installs no hypervisor**, and has no setting for one. Projects differ in which one they need, and
  in which version. It comes from the project's [dev shell](dev-shells.md), like all other tools.
- **Only sessions have KVM.** The VM that prepares a dev shell does not.

## Rosetta

_Milestone "Rosetta"._ With this extension, a VM on a Mac also runs programs for Intel and AMD processors (`amd64`).
`--rosetta` switches it on for one session.

```toml
[rosetta]
enable = true   # default: false
require = true  # default. With false, a session without Rosetta is possible
```

- **Such programs start like all others**, also in containers. Apple's Rosetta translates them. Some do not work: programs
  for 32 bits, debuggers that look into a translated program, and everything in a root folder without `/proc`.
- **It is off by default.** Without it, a VM is the same as before.
- **They bring their own libraries.** The system of the VM has none for this processor. Containers and programs from Nix
  contain what they need, and a single downloaded program often does not.
- **Only Macs with an Apple processor have it**, and they need macOS 26 or newer. Older versions of Rosetta do not work with
  the kernel of the VM. Since macOS 27, it is a part of the system. Before that, it has to be installed. hotdesk does not
  install it, but says how. If it is missing, or on another system, hotdesk refuses to start before it prepares anything. With
  `require = false`, it warns and goes on without. A configuration can therefore be used on Macs and Linux computers.
- **Only sessions have it.** The VM that prepares a dev shell does not.
- Apple reduces what Rosetta can do in future versions of macOS. It is open for how long this works.

Later: Nix in the VM could also build for this processor.

## Docker

_Milestone "Containers"._ With this extension, `docker` commands work in the VM, including Compose and Buildx.
`--docker` switches it on for one session.

```toml
[docker]
enable = true   # default: false
```

- **It is the real Docker, not a replacement.** Projects and their tools expect its commands and its socket, and others
  only imitate them.
- **It is a part of the image, but switched off.** Nothing has to be installed for a session. The image is
  larger for everyone, but a session without Docker does not start slower.
- **It starts on first use**, so that it does not slow down a start with it either.
- **Every VM has a Docker of its own.** The agent cannot see or change containers of the host or of other VMs.
- **The agent can use it without `sudo`.** It has full rights inside the VM. The VM is the boundary, so
  limiting Docker would add restrictions and no protection.
- **It works on every computer**, so there is no `require`.
- **Containers use the network of the VM**, with the same limits, see [networking](networking.md). They need no
  settings for that. `localhost` in a container is the container, so the VM's settings for its proxy
  are not passed on, and a program that gets them anyway has no connection.
- **An open port does not show that another container is ready.** Every name seems to exist in the VM, also that of a
  container that does not run, and connections to it are accepted at first. A `healthcheck` with
  `condition: service_healthy` works.
- **What a container writes to the project belongs to the user on the host**, whichever user the container has. On a
  Mac, every user in a container can also read and change all of the project. On Linux, only root and the user
  with the agent's ID can, as with any Docker on Linux. A database that runs as another user and has its data in the
  project therefore only works on a Mac. A volume works everywhere.
- **Everywhere else in the VM, also in [caches](storage.md), files belong to the user of the container.** The agent
  may need `sudo` to change or delete them.
- **A session does not wait for containers when it ends.** They are stopped without a warning, like a computer that loses
  power. Caches that they use are still saved, with everything that was written until then. Docker itself gets the time to
  stop properly, because its images would not be complete otherwise.
- **A dev shell is the wrong place for it.** An engine needs a system service, user ID ranges
  and network rules, which a dev shell cannot set up.
- **Images and the build cache are kept** for later sessions, see [storage](storage.md#docker-images). This needs no
  setting.
- **Everything else starts fresh:** containers, volumes, networks, logins and settings of Docker, whatever was running at
  the end. A new session therefore never runs something that an earlier one has left behind.
- **Only sessions have it.** The VM that prepares a dev shell does not.
- **There is no login for private registries.** It will come from the host's side of the network, so that the VM never sees
  it.
- **Images for Intel and AMD processors need [Rosetta](#rosetta)**, to run and to build them. Without it, their programs
  end with "exec format error".

## Cargo

An idea of how it could look, not a commitment. Until then, a project lists the
[caches](configuration.md#caches) itself.

```toml
[cargo]
enable = true

# The defaults:
cache-downloads = true
cache-target = true
target-dir = "target"   # for example "rust/target" if a repository contains more than Rust
```

- **One setting is enough for a usual project.** The section produces the same caches that a user could write.
  Whoever knows the project's tools does not have to know their folders.
- **Sections are named after the tool, not after what they do.** `[cargo]` can therefore also contain settings
  that have nothing to do with caches, and `[caches]` stays free of tools.
- Tools that need more than a path, such as a compiler cache, get a section in the same way. They can
  start services or prepare the VM, and it looks no different to the user.

## Ideas

None of these are designed yet.

- **Rust:** a compiler cache, with a service on the host that stores the results. A service
  can handle several VMs at once where file locks cannot.
- **Node:** a cache or registry mirror for packages
- **Browser:** a headless browser that the agent can control
