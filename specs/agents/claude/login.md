# Login

Claude in the VM uses the login in its [configuration folder](overview.md), or a token in the environment.

On a Mac, Claude usually keeps its login in the Keychain, which the VM cannot see. The user therefore logs in
once inside a VM. The login is then in the folder, and later sessions find it.

On Linux, Claude always keeps the login in the folder, so the VM and the host share it. The agent can replace
or delete it, and Claude on the host then uses another account or asks for the login again. A separate folder
for VMs avoids this, but also separates the settings and the history.

An agent can read every login that is in the VM, also those of MCP servers. It is
[planned](../../networking/secrets.md) that some logins can stay on the host, but for Claude's own login this
is only an idea.

## Variables

The built-in `claude` gets the host's variables for Claude. Those that contain paths of the host are left out,
and so are those that describe a session in which hotdesk itself was started. Other profiles only get the
[variables](../../host-configuration/variables.md) that the configuration names.

Credentials of cloud providers are never passed on by themselves. If Claude is set up to use one, hotdesk says
that the configuration has to name them. It also warns if the address of Claude's API is the computer itself,
because this would be the VM.
