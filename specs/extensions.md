# Extensions

An extension bundles what is needed to support a tool, so that a project can switch it on with one setting instead of
repeating the details. Extensions are part of hotdesk. They are not loaded at run time, and there is no public plugin
interface.

| Extension           | What it is for                                              | Default   |
| ------------------- | ----------------------------------------------------------- | --------- |
| [Nix](#nix)         | Keep what Nix builds, and use the binary caches of the user | Always on |
| [KVM](#kvm)         | Run VMs in the VM                                           | Off       |
| [Rosetta](#rosetta) | Run programs for Intel and AMD processors in a VM on a Mac  | Off       |
| [Docker](#docker)   | Run and build containers in the VM                          | Off       |

## What one may do

An extension produces the same [generic rules](host-configuration.md#building-blocks) as the rest of the configuration, such as
mounts and files. It can also:

- change something in the VM before the agent starts
- ask the host for an ability of the VM that is usually off
- keep data for later sessions, and finish its work at the end of one

**Every extension has its own section in the configuration.** All but Nix are off until `enable = true` is set there.

**Every extension that can be switched on also has an option with the name of its section**, such as `--kvm` for `[kvm]`. It
does the same as `enable = true`, but only for one session, and wins over the configuration. All other settings of the section
still count. There is no option that switches an extension off.

**Only sessions have what can be switched on.** The VM that prepares a [dev shell](dev-shells.md) does not.

**If the computer cannot do what an extension needs**, hotdesk refuses to start before it prepares anything, and says what is
missing. With `require = false`, it warns and goes on without the extension, so that one configuration suits different
computers. This setting only exists for KVM and Rosetta, as the others work everywhere. `hotdesk doctor` also
[checks](cli.md#doctor) this.

## Nix

Agents also build and check projects with Nix. This extension keeps the results, and lets Nix use the binary caches of the user.
It is always on, because Nix is a part of every VM.

**What a session builds is kept for the next one**, without any setting. See [storage](storage.md#nix-builds).

**Binary caches** are listed in the configuration:

```toml
[nix.caches.work]
url = "https://cache.example.org/main"
public-keys = ["main:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="]
```

- **Every one has a name**, like all entries in the [configuration](configuration.md). A project can therefore add one to those
  of the global file, or switch one off. The public cache of Nix is always there.
- **hotdesk does not take over the host's settings for Nix.** They can contain logins, and caches that only work there.
- **They are for all VMs**, also for the one that prepares a dev shell, where they save the most time. A change does not prepare
  a shell again.
- **Each one needs its public keys.** Nix ignores what is not signed with one of them.
- **Sessions only read from them.** hotdesk uploads nothing, because a changed result would otherwise reach every computer that
  trusts the cache.
- **If one cannot be reached, Nix goes on without it.** It may then build for a long time what it could have downloaded.
- **Only those without a login work so far.**

### Logins for binary caches

Not built yet. They come with the milestone "Network sandbox". Until then, `login` is an error that says so.

```toml
[nix.caches.private]
url = "https://cache.example.org/private"
public-keys = ["private:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="]
login = { file = "~/.secrets/nix-cache" }
```

- **`login` names a file of the host with the secret.** No VM ever sees it, because the [proxy](networking.md#logins) on the
  host adds it to the requests.
- **It should only allow reading.** The agent cannot see the secret, but can use the cache with it. The same goes for a flake
  while its shell is prepared.

## KVM

Programs in the VM can run VMs of their own, for example to work on hotdesk itself. `--kvm` switches it on for one session.

```toml
[kvm]
enable = true   # default: false
require = true  # default. With false, a session without KVM is possible
```

- **It is off by default**, because it makes the start slightly slower and exposes more of the host: the agent can reach the
  host's code for nested virtualization.
- **Not every computer can do this.** A Mac needs an M3 chip or a newer one, and macOS 15 or newer. On Linux, the processor and
  the kernel have to support it, which few ARM computers do. A hotdesk VM cannot pass it on to VMs in it.
- **hotdesk installs no hypervisor**, and has no setting for one. Projects differ in which one they need, and in which version.
  It comes from the project's dev shell, like all other tools.

## Rosetta

A VM on a Mac also runs programs for Intel and AMD processors (`amd64`), which Apple's Rosetta translates. `--rosetta` switches it
on for one session.

```toml
[rosetta]
enable = true   # default: false
require = true  # default. With false, a session without Rosetta is possible
```

- **Such programs start like all others**, also in containers. Some do not work: programs for 32 bits, debuggers that look into
  a translated program, and everything in a root folder without `/proc`.
- **They bring their own libraries.** The system of the VM has none for this processor. Containers and programs from Nix contain
  what they need, and a single downloaded program often does not.
- **Only Macs with an Apple processor have it**, and they need macOS 26 or newer. If Rosetta still has to be installed, hotdesk
  says how, but does not do it.
- **It is open for how long this works**, because Apple reduces what Rosetta can do in future versions of macOS.

## Docker

`docker` commands work in the VM, including Compose and Buildx. `--docker` switches it on for one session.

```toml
[docker]
enable = true   # default: false
```

- **It is the real Docker, not a replacement.** Projects and their tools expect its commands and its socket, and others only
  imitate them.
- **It is a part of the image**, because it needs more of the system than a dev shell can set up. The image is larger for
  everyone, but Docker only starts when it is first used, so it slows down no start.
- **Every VM has a Docker of its own.** The agent cannot see or change containers of the host or of other VMs.
- **The agent can use it without `sudo`.** The VM is the boundary, and the agent has full rights in it anyway.
- **Images and the build cache are [kept](storage.md#docker-images)** for later sessions, without any setting, and nothing else
  of Docker.
- **Containers are stopped without a warning when a session ends**, like a computer that loses power, so that nobody has to wait
  for them. [Caches](storage.md#simple-cache) that they use are still saved, with everything that was written until then.
- **There is no login for private registries** yet.
- **Images for Intel and AMD processors need [Rosetta](#rosetta)**, to run and to build them.

**Network:** containers use the [network](networking.md) of the VM, with the same limits and without any settings.

- `localhost` in a container is the container, so the VM's settings for its proxy do not work there and are not passed on.
- An open port does not show that another container is ready, because connections to every name are accepted at first, also to a
  container that does not run. A `healthcheck` with `condition: service_healthy` works.

**Files:**

- **What a container writes to the project belongs to the user on the host**, whichever user the container has.
- **On a Mac, every user in a container can read and change all of the project.** On Linux, only root and the user with the
  agent's ID can. A database that runs as another user and has its data in the project therefore only works on a Mac. A volume
  works everywhere.
- **Everywhere else in the VM, also in caches, files belong to the user of the container.** The agent may need `sudo` to change
  or delete them.

## Later

These are ideas and not designed yet.

- **Cargo:** a section `[cargo]` that produces the usual [caches](configuration.md#caches) for downloads and build output, so that
  nobody has to know the folders. Until then, a project lists them itself. Sections are named after the tool and not after what
  they do, so that `[caches]` stays free of tools.
- **Rust:** a compiler cache, with a service on the host that stores the results. A service can handle several VMs at once where
  file locks cannot. No extension runs something on the host so far.
- **Node:** a cache or registry mirror for packages
- **Browser:** a headless browser that the agent can control
- **Docker:** logins for private registries. They would come from the host's side of the network, so that the VM never sees them.
- **Rosetta:** let Nix in the VM build for Intel and AMD processors
