# Docker images

Sessions using the [Docker extension](../extensions/docker.md) automatically persist downloaded images and
build caches across sessions so later runs do not have to re-pull or rebuild them. No extra configuration is
needed.

Docker storage is shared across all worktrees of a repository and follows the same
[last-exit-wins saving model](caches/saving.md) as caches.

A session that only runs existing containers saves nothing. If the Docker daemon fails to shut down cleanly at
session exit, hotdesk warns and leaves the previously saved images untouched.

## What is not kept

Only images, their tags, and build cache layers persist. Containers, volumes, networks, and daemon settings are
discarded at session end, so nothing started by a previous session can auto-start in the next one. This is
enforced before Docker starts, regardless of what an earlier session left behind.

An earlier session can still tamper with stored images or build state, which could cause Docker in a later
session (including in another worktree of the same repository) to modify or delete files that session can write
to.

## Problems and size

Running `docker image prune` or `docker builder prune` inside a session reclaims space once the session exits.
Docker storage shares the same [size limit](cleanup.md#size) as caches.

If Docker storage becomes corrupted and the daemon refuses to start, run `hotdesk cache delete` to reset it
(note that this also [deletes](cleanup.md#deleting) the project's caches and Nix builds).
