# Network sandbox

**Planned, not yet implemented.** Until it is built, VM [network access](overview.md) is unrestricted.

The network sandbox restricts which hosts a VM can contact, so an agent that makes a mistake—or follows a
prompt injection from an external page—cannot reach arbitrary internal services or send data anywhere it likes.

## Allowed hosts

A VM can only connect to explicitly allowed hostnames. You configure the allowlist, and hotdesk automatically
adds endpoints required by the agent and any configured [Nix binary caches](../extensions/nix.md#binary-caches).
If a binary cache redirects downloads to another host, that host must also be allowed.

hotdesk validates resolved IP addresses as well, so an allowed hostname cannot resolve to the host machine or
the local network unless internal servers are explicitly permitted.

Blocked connection attempts are surfaced to the user with an easy way to approve a host. An agent can never
approve hosts itself.

## Services on the host

A dedicated hostname refers to the host machine, restricted to explicitly allowed ports—letting a VM connect to
a local database on the host while keeping all other host services unreachable.

## Logins

Alongside the sandbox, VMs will be able to use [credentials without seeing the secret](secrets.md).

## Limits

An agent can still send data to any allowed host. An allowlist makes data exfiltration harder, but cannot
prevent it completely.
