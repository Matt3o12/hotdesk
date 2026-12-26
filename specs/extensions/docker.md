# Docker

With this extension, `docker` works in the VM, including Compose and Buildx. An agent can start the services
of a project or build its images.

```toml
[docker]
enable = true  # default: false
```

`hotdesk --docker claude` switches it on for one session.

Every VM has a Docker of its own, so the agent cannot see or change containers of the host or of other VMs. It
is the real Docker and not a replacement, because projects expect its exact behaviour. The agent can use it
without `sudo`.

[Images and the build cache](../storage/docker.md) are kept for later sessions. Containers are stopped without
a warning when the session ends, as if the computer had lost power.

Images for Intel and AMD processors need [Rosetta](rosetta.md), to run and to build them.

## Network

Containers use the [network](../networking/overview.md) of the VM and need no settings for it. `localhost` in
a container is the container itself.

A connection to another container seems to succeed at first even if it does not run. An open port therefore
does not show that a service is ready. A `healthcheck` with `condition: service_healthy` does.

## Files

What a container writes to the project belongs to the user on the host, whichever user the container has.

On a Mac, every user in a container can read and change the whole project. On Linux, only root and the user
with the same ID as the agent can. A database that runs as another user can therefore only keep its data in
the project on a Mac. A volume works on both, but ends with the session.

Everywhere else in the VM, also in caches, files belong to the user of the container. The agent may need
`sudo` to delete them.

## Later

- Logins for private registries, which do not work yet. The VM should
  [never see them](../networking/secrets.md)
