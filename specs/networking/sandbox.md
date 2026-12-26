# Network sandbox

**Nothing of this is built yet.** This file says what is agreed. Until then, the [network](overview.md) is not
restricted.

The sandbox will limit which hosts a VM can reach. An agent that makes a mistake, or follows instructions from
a website, then cannot reach every service of the user.

## What is agreed

Only allowed host names can be reached. The list comes from the configuration, with defaults for the agent
itself. The [binary caches](../extensions/nix.md#binary-caches) in the configuration are allowed as well. If
one of them redirects downloads to another host, that host has to be allowed too.

The resolved address is checked too, so that an allowed name cannot lead to the host or the local network.
Internal servers have to be allowed explicitly.

The user sees blocked attempts, and allowing a host should be easy. The agent must not be able to approve
anything.

A special name will stand for the host, limited to chosen ports, for example for a database that runs there.
It comes with the sandbox because it needs the same rules.

[Logins](secrets.md) that a VM can use without seeing them are planned together with the sandbox.

## Limits

An agent can still send data to every allowed host. A list of allowed hosts makes leaks harder and does not
prevent them.

## Open questions

- How does the user see blocked attempts, and how do they allow a host?
- What does the list look like in the configuration, and which hosts are in it by default?
- What happens if a program connects to an IP address without a name?
- What is the special name for the host, and how are its ports chosen?
- Can a VM reach the [forwarded ports](forwarding/overview.md) and the names of other VMs?
