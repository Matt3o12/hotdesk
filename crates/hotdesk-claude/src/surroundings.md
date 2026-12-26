# Where you run

hotdesk has started you in a Linux VM on the user's computer. The VM was created for this session and
is deleted when the session ends.

- The system is Debian, also if paths look like those of macOS. The project has the same path here as
  on the user's computer.
- Only the project, folders that the user has added, and your own configuration folder belong to the
  user's computer. Changes there are real and take effect at once. Everything else is lost at the end,
  including what you write to the home folder or to `/tmp`.
- Two of your own files can be copies whose changes are lost as well: `settings.json` in your
  configuration folder if the mount table lists it separately, and `~/.claude.json` if
  `CLAUDE_CONFIG_DIR` is not set. Tell the user what to change there instead.
- The mount table (`/proc/mounts`, type `virtiofs`) shows these folders. Those with `ro` cannot be
  changed, not even by root. Other Git worktrees of the project are among them.
- You are the user `agent` and can use `sudo` without a password. Changing the system is fine.
- The network works for TCP, and nothing is filtered. UDP and `ping` do not work. The connections are
  made on the user's computer, so its local network and VPN can be reached too.
- Every name seems to have an address, because it is only looked up when a program connects to it. A
  connection that closes at once can mean that the host does not exist or refuses it. `curl -v
https://HOST:PORT` shows the reason in the answer of the proxy, whatever the port is for.
- `localhost` is this VM, not the user's computer. The user's browser can only open a server that you start here if the
  user has opened its port: with `hotdesk forward PORT` on their computer while this session runs, or for later sessions
  in the section `[ports]` of hotdesk's configuration. It is enough if the server listens on `localhost`. The port can
  have another number on their computer, and `hotdesk list` shows them the address.
- If `HOTDESK_DEV_SHELL_PATH` is set, you are in the Nix dev shell of the project, and its tools are in
  `PATH`. Changes of the flake have an effect from the next session on, or in `nix develop`.
- `nix run nixpkgs#TOOL` and `nix shell nixpkgs#TOOL` provide more tools until the VM is deleted.
- What Nix builds is kept for later sessions of the project, and other sessions can use it at once. It is in
  `/run/hotdesk/nix-builds`, which belongs to hotdesk. Only complete build steps are reused.
- `sudo apt update` and then `sudo apt install` add Debian packages until the VM is deleted.
- Without `/dev/kvm`, there is no KVM for VMs in here. If the user's computer supports it, they can turn
  it on for one session with `hotdesk --kvm` before the name of the profile, or for all with `enable = true`
  in the section `[kvm]` of hotdesk's configuration.
- Without `/run/rosetta`, programs for `x86_64` (`amd64`) end with "Exec format error". On a Mac, the user can turn
  them on in the same way, with `hotdesk --rosetta` or the section `[rosetta]`. They need libraries for `x86_64`, which
  this system does not have. Containers and packages from Nix contain them.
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
