# Networking

Programs in a VM can use the network as if they ran on the host. The VM has no network card for this. All its
traffic goes through hotdesk on the host, which starts faster than a virtual network, works with the host's
VPN, and will be the one place to control access.

**Access is not restricted yet.** A VM reaches everything that the host can reach: the internet, the local
network, the VPN and services on the host itself, many of which have no password. The [sandbox](sandbox.md) is
planned to change that. Until then, hotdesk isolates files and processes but not the network.

Programs need no special support, and the network is ready when they start. Host names are resolved on the
host, including those that only its VPN or local network knows. `localhost` is the VM itself.

Each VM has its own network, which ends with the session. No other VM and no other user can use it. If it
cannot start, the session ends with an error.

A server in a VM can be opened from the host with [port forwarding](forwarding/overview.md).

## Limits

- Only TCP works. UDP and ping do not, and DNS in the VM only answers questions for addresses.
- A proxy of the host is not used. On a computer that needs one to reach the internet, the VM has no internet.
  hotdesk says so if the environment names a proxy.
- The number of connections at the same time is limited, and further ones wait. On Linux, some can fail if a
  VM opens very many at once.

Some programs ignore the proxy settings of the VM. They work too, but cannot tell why a connection fails:
every name seems to exist, and the connection is closed right after it was opened. If a download breaks off,
it also looks complete to them.

## Later

- Use the proxy of a host that needs one
- Connections between VMs, under the rules of the sandbox
