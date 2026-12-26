# Networking

Programs inside a VM access the network much as they would on the host. Rather than attaching a virtual network
card, hotdesk opens every outbound connection from the host on the VM's behalf. This boots faster, works
seamlessly with host VPNs, and gives hotdesk a single place to enforce access rules.

**Outbound access is not restricted yet.** A VM can currently reach everything the host can reach: the
internet, the local network, VPNs, and services listening on the host itself (many of which have no
authentication). The planned [network sandbox](sandbox.md) will restrict this. Until then, hotdesk isolates
files and processes, but not network access.

Networking is ready as soon as programs start and requires no special setup. DNS resolution happens on the
host, including names only known to a VPN or local network. Inside the VM, `localhost` refers to the VM itself.

Each VM gets its own isolated network channel that closes when the session ends. No other VM or host user can
use it. If networking fails to initialize, the session exits with an error.

To reach a server running inside a VM from the host, use [port forwarding](forwarding/overview.md).

## Limits

- Only TCP is supported. UDP and ICMP (`ping`) do not work, and DNS inside the VM only answers address lookups.
- Host HTTP proxies are not used. On networks that require a proxy to reach the internet, the VM has no
  internet access; hotdesk warns if proxy variables are set in the host environment.
- Concurrent connections are capped, with excess connections queued. On Linux, opening very many connections at
  once may cause some to fail.

Programs that ignore the VM's proxy settings still work, but receive less accurate error reporting: every
hostname appears to resolve, failed connections close immediately after opening, and interrupted downloads may
appear complete.

## Later

- Support routing through a host HTTP proxy when required
- Allow VM-to-VM connections governed by sandbox rules
