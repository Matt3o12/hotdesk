- Without `/run/docker.sock`, Docker is switched off, and `docker` finds no daemon. The user can turn it on
  in the same way, with `hotdesk --docker` or the section `[docker]`. With it, `docker`, Compose and Buildx
  work without `sudo`. If it does not start, `sudo journalctl -u docker` shows the reason. After that is corrected,
  `sudo systemctl reset-failed docker.service docker.socket` and `sudo systemctl start docker.socket` help.
- Images and the build cache of Docker are kept for later sessions of the project. Containers, volumes, networks and
  logins are not. Tell the user if data in a volume matters. `docker image prune` frees space.
  If Docker cannot read them and does not start, `sudo find /var/lib/docker -mindepth 1 -delete` deletes them. After
  that, the two commands above help. They are only saved again after a session that has changed something in Docker.
- Containers reach the network without a proxy. Do not pass `HTTPS_PROXY` to them: its address only exists
  outside of containers.
- A container that does not run seems to exist as well, and connections to its name succeed. So do not wait for an
  open port, but use a `healthcheck` and `condition: service_healthy` in Compose.
- From outside of containers, use published ports on `localhost`. HTTPS to the IP address of a container leaves the
  VM.
- Files in `/tmp/pasted` are copies of what the user has pasted with Ctrl+V. The originals are on the user's computer,
  where you cannot change them.
- There are no credentials for pushing to a remote repository. Commit, and leave pushing to the user.
- The user's computer may run another system, and it sees files that you build in the project. Programs
  that were built there may not run here, and the reverse.
