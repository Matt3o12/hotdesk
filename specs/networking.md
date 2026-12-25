# Networking

A VM has no network card. All traffic goes through the hotdesk process on the host.

This starts faster than a virtual network, does not depend on the host's address
assignment, works with the host's VPN, and gives us one place to control access.

## Open network

_Milestone "Network"._ Before it, VMs have no network at all.

- **Everything is allowed.** hotdesk passes on every connection the host can make.
- **Programs need no special support.** Those that understand proxy settings use the proxy
  directly, and a tunnel in the VM catches the rest.
- **Host names are resolved outside the VM**, as the host does it for itself. This includes names that
  only its VPN or its local network knows.
- Only TCP works. UDP and ping do not.
- **Connections behave like those of the host.** They can be idle for as long as both sides want, and
  one side can finish sending before the other. After that, half an hour of silence ends them. If a host has IPv6 and IPv4 addresses, the VM reaches
  it over whichever works.
- **A connection that breaks looks like one that ended.** Programs in the VM do not see the reset by the
  server, only that nothing more arrives. Those that know how much to expect notice that something is
  missing. A program that is still sending may learn of it only some seconds later. In return, it
  still gets a short answer that the server gave before it closed the connection. A long one can be cut
  off, as on the host.
- **Programs that use the proxy learn why a connection fails.** For others, every name seems to exist,
  and a connection that fails is closed right after it was opened.
- **The VM's DNS only knows addresses.** Other questions, for example for mail servers, have no answer.
- **Programs start when the network is ready**, so the first connection never fails because it came too
  early.
- **The network ends with the session**, and no other VM or user can use it.

hotdesk makes all connections directly. It does not use a proxy that is set up on the host, and says so
if the environment names one. Settings for a proxy are not passed on either. A computer that needs one to
reach the internet has no internet in the VM.

`localhost` always is the VM, also for programs that only ask the DNS. A setting that means the host with it, such as the address of a local
server for Claude's API, does not work, and hotdesk warns about the most likely one.

The number of connections at the same time is limited. Further ones wait. On Linux, some of them fail instead if
a VM opens very many at once.

If the network of a VM cannot start, hotdesk ends the VM and says why. No program runs without it.

This also gives the VM access to the local network, the VPN and services on the host
itself, many of which have no password. Until there is an allowlist, hotdesk isolates files
and processes but not the network.

## Port forwarding

_Milestone "Port forwarding"._ A server that an agent starts, for example a web application on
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

_Milestone "Network sandbox"._

- **Only allowed host names can be reached.** The list comes from the configuration, with
  defaults for the agent itself.
- **The resolved address is checked too**, so that an allowed name cannot lead to the host
  or the local network. Internal servers have to be allowed explicitly.
- **Blocked attempts are visible** to the user, and allowing a host should be easy. How this
  looks is open. The agent must not be able to approve anything.
- **Limits:** an agent can still send data to any allowed service. An allowlist makes leaks
  harder and does not prevent them.

## Later

- Use the proxy of a host that needs one
- Connections between VMs, under the same rules
