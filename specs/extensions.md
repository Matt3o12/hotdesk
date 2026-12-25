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

An extension is off unless the configuration enables it, and it has its own section there. Apart from
preparing the VM and asking for such an ability, it cannot do anything that the rest of the
configuration could not grant. The interface grows with the
extensions that exist, and is not designed in advance.

**Every extension also has an option with the name of its section**, such as `--kvm` for `[kvm]`. It does the same as
`enable = true`, but only for one session, and wins over the configuration. All other settings of the section
still count. There is no option that switches an extension off.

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

## Containers

_Milestone "Containers"._ This is an extension too. With one setting, every VM of a project has a working container
engine, and `docker` commands simply work.

- **The engine is part of the image but switched off.** The setting switches it on when the
  VM starts. This needs no second image and no installation, and Debian is no obstacle: the
  image's packages and services are defined in Nix either way.
- **It should start on first use**, so that it does not slow down the start.
- **It runs with full rights inside the VM.** The VM is the boundary, so a rootless engine
  would add restrictions and no protection.
- **A dev shell is the wrong place for it.** An engine needs a system service, user ID ranges
  and network rules, which a dev shell cannot set up. The dev shell can still bring client
  tools such as Compose.
- Images and containers disappear with the VM at first. A [cache](storage.md#simple-cache) of the project
  cannot hold them, because it is limited to the home folder and the project. The extension could add one.

Open: Docker or Podman. Projects expect Docker's commands and socket, which Podman can
imitate. If the engine makes the image much larger, it can become a separate image.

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
- Tools that need more than a path, such as Nix or a compiler cache, get a section in the same way. They can
  start services or prepare the VM, and it looks no different to the user.

## Ideas

None of these are designed yet.

- **Rust:** a compiler cache, with a service on the host that stores the results. A service
  can handle several VMs at once where file locks cannot.
- **Node:** a cache or registry mirror for packages
- **Browser:** a headless browser that the agent can control
