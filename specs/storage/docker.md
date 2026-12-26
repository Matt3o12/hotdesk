# Docker images

Sessions with [Docker](../extensions/docker.md) keep their images and their build cache, so that a later
session does not have to download and build them again. There is nothing to configure.

All worktrees of a repository share them, and they are saved like a [cache](caches/saving.md): the session
that ends last wins.

A session that only runs containers saves nothing. If Docker does not stop properly at the end, hotdesk says
so and keeps the images as they were before the session.

## What is not kept

Only images, their names and the results of builds are kept. Containers, volumes, networks and Docker's
settings end with the session, so nothing that an earlier session has started runs again by itself. This is
enforced before Docker starts, whatever the earlier session has left behind.

An earlier session can still do harm: it can change the images, and it can make Docker change or delete
everything that the next session may write to, also in another worktree of the repository.

## Problems and size

`docker image prune` and `docker builder prune` in a session free space once the session has ended. The images
have the same [size limit](cleanup.md#size) as caches.

If Docker cannot read the images and no longer starts, `hotdesk cache delete` helps. It also
[deletes](cleanup.md#deleting) the caches and Nix builds of the project.
