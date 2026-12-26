# Login

Inside the VM, Claude authenticates using either the login stored in its
[configuration folder](overview.md) or an API token in the environment.

On macOS, Claude normally stores its login in the Keychain, which the VM cannot access. Log in once inside a
VM; Claude saves the credentials in its configuration folder, and subsequent sessions reuse them automatically.

On Linux, Claude always stores its login in the configuration folder, so the VM and host share it. Because the
agent can modify or delete those credentials, it could log out or switch accounts for Claude on the host. Using
a separate `state` folder for VMs avoids this, at the cost of separate settings and history.

An agent can read any credentials present in the VM, including MCP server logins. A
[planned feature](../../networking/secrets.md) will keep some credentials on the host; doing the same for
Claude's own login is only a future idea.

## Variables

The built-in `claude` profile forwards Claude-related environment variables from the host, omitting variables
that contain host paths or describe an outer session from which hotdesk was launched. Custom profiles only
receive [variables](../../host-configuration/variables.md) explicitly listed in the configuration.

Cloud provider credentials are never forwarded automatically. If Claude is configured to use a cloud provider,
hotdesk instructs you to pass the required variables in the configuration. hotdesk also warns if Claude's API
URL points to localhost, since inside the VM localhost refers to the VM itself.
