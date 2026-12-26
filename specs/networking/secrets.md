# Logins without secrets in the VM

**Nothing of this is built yet.** It is planned together with the [sandbox](sandbox.md), and this file says
what is agreed.

An agent can read everything in its VM, also a login that it needs for a service. In the future, the login can
stay on the host. hotdesk adds it to the requests of the VM, so that programs can use the service without
having the secret.

The first use will be [binary caches](../extensions/nix.md#binary-caches-with-a-login) for Nix that are not
public. Registries for Docker come later. Claude's own login is only an idea.

## What is agreed

- Only the exact host in the configuration gets the login. If a server redirects to another host, that one
  does not get it.
- The login is only sent over an encrypted connection, after hotdesk has checked the certificate of the
  server.
- hotdesk has to open encrypted connections for this. It only does so for hosts with a login, and the VM
  trusts it for them. All other connections stay encrypted from the program to the server.
- hotdesk adds the whole login by itself. It does not replace a placeholder in the VM, because programs such
  as Nix encode a login before they send it.

## Limits

The agent cannot see the secret, but it can use the service with it. A login should therefore only allow what
the agent may do, such as reading.
