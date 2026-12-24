# Networking

A VM has no network card. All traffic goes through the hotdesk process on the host.

This starts faster than a virtual network, does not depend on the host's address
assignment, works with the host's VPN, and gives us one place to control access.

## Open network

*Milestone "Network".* Before it, VMs have no network at all.

- **Everything is allowed.** hotdesk passes on every connection the host can make.
- **Programs need no special support.** Those that understand proxy settings use the proxy
  directly, and a tunnel in the VM catches the rest.
- **Host names are resolved outside the VM.**
- Only TCP works. UDP and ping do not.

This also gives the VM access to the local network, the VPN and services on the host
itself, many of which have no password. Until there is an allowlist, hotdesk isolates files
and processes but not the network.

## Port forwarding

*Milestone "Port forwarding".* A server that an agent starts, for example a web application on
port 3000, only exists inside the VM. Without help, a browser on the host cannot open it.

- **From the host into the VM:** a port in a running VM becomes available on the host, only on the
  host's own local address. It can be requested while the VM is running or set in the
  configuration.
- **Several VMs can use the same port**, because the host port can differ. A name per VM,
  such as `<vm>.localhost`, would be nicer than remembering numbers.
- **From the VM to the host:** a special name stands for the host, limited to chosen ports.
  Example: a database that runs on the host.
- Forwarding ends with the VM.

This belongs to the same component as the proxy, so that all connections in either
direction follow one set of rules.

## Network sandbox

*Milestone "Network sandbox".*

- **Only allowed host names can be reached.** The list comes from the configuration, with
  defaults for the agent itself.
- **The resolved address is checked too**, so that an allowed name cannot lead to the host
  or the local network. Internal servers have to be allowed explicitly.
- **Blocked attempts are visible** to the user, and allowing a host should be easy. How this
  looks is open. The agent must not be able to approve anything.
- **Limits:** an agent can still send data to any allowed service. An allowlist makes leaks
  harder and does not prevent them.

## Later

- Connections between VMs, under the same rules
