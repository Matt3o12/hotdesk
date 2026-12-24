# Extensions

*Milestone "Extensions".*

An extension bundles what is needed to support a tool, so that a project can switch it on
with one setting instead of repeating the details. Extensions are part of hotdesk. They
are not loaded at run time, and there is no public plugin interface.

An extension produces the same generic rules as the built-in sections, see
[host-configuration](host-configuration.md), and adds storage and services.

## What one may do

- Add mounts, files, environment variables and storage
- Start something in the VM before the agent starts
- Run a service on the host for as long as it is needed

An extension is off unless the configuration enables it. It cannot do anything that the
configuration could not grant, and it has its own section there. The first real extension
should shape the interface.

## Containers

*Milestone "Containers".* This is an extension too. With one setting, every VM of a project has a working container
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
- Images and containers disappear with the VM unless they are put into a cache.

Open: Docker or Podman. Projects expect Docker's commands and socket, which Podman can
imitate. If the engine makes the image much larger, it can become a separate image.

## Ideas

None of these are designed yet.

- **Rust:** a compiler cache, with a service on the host that stores the results. A service
  can handle several VMs at once where file locks cannot.
- **Node:** a cache or registry mirror for packages
- **Browser:** a headless browser that the agent can control
