# Docker

With the Docker extension enabled, `docker`—including Compose and Buildx—works inside the VM so an agent can
start project services or build container images.

```toml
[docker]
enable = true  # default: false
```

Pass `--docker` (`hotdesk --docker claude`) to enable it for a single session.

Each VM runs its own isolated Docker daemon, so the agent cannot see or affect containers on the host or in
other VMs. hotdesk runs real Docker rather than a substitute because projects often rely on its exact
behaviour. The agent can run `docker` without `sudo`.

[Images and build caches](../storage/docker.md) persist across sessions. Running containers are terminated
immediately when the session ends, as if power were cut.

Running or building `amd64` (Intel/AMD) images on Apple silicon requires [Rosetta](rosetta.md). On x86_64 machines,
they run natively.

## Network

Containers share the VM's [network](../networking/overview.md) with no extra configuration. Inside a container,
`localhost` refers to the container itself.

Because of how the VM's network stack works, TCP connections to another container can initially appear to
succeed even when the target service is not running. An open port alone does not prove readiness; use a
`healthcheck` with `condition: service_healthy` instead.

## Files

Files written by a container into the project belong to the host user, regardless of which UID the container
runs as.

On macOS, any user inside a container can read and write the entire project. On Linux, only root and the UID
matching the agent can. Consequently, a database container running as a non-root user can store data in the
project folder on macOS, but not on Linux; a Docker volume works on both platforms, though it does not outlive
the session.

Everywhere else in the VM (including caches), files belong to the container's user, so the agent may need
`sudo` to remove them.

## Later

- Authentication for private registries, keeping credentials [out of the VM](../networking/secrets.md)
