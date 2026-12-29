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
