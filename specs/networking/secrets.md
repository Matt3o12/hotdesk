# Logins without secrets in the VM

**Planned, not yet implemented.** Designed to ship alongside the [network sandbox](sandbox.md).

Because an agent can read everything inside its VM, any credential placed in the VM is exposed to it. With this
feature, credentials remain on the host: hotdesk injects them into outbound requests so tools in the VM can
authenticate without ever holding the secret.

The first target is [authenticated Nix binary caches](../extensions/nix.md#binary-caches-with-a-login).

## How a login is protected

- Credentials are only injected for the exact hostname configured. Redirects to another host never receive the
  secret.
- Credentials are only sent over TLS, after hotdesk verifies the server's certificate.
- To inject credentials into HTTPS requests, hotdesk terminates TLS only for hosts that have a configured
  login, and the VM trusts hotdesk's certificate for those hosts. All other TLS connections remain end-to-end
  encrypted.
- hotdesk injects the full credential itself rather than substituting a placeholder token in the VM, because
  tools such as Nix transform credentials (for example, base64-encoding them) before sending them.

## Limits

Although the agent cannot extract the secret, it can still make requests using that credential. Always scope
credentials to the minimum permissions needed (such as read-only access).

## Later

- Private [Docker registry](../extensions/docker.md) credentials
- Injecting the agent's own API credentials
