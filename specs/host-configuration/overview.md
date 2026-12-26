# Host configuration

Tools in the VM only behave as the user expects if they get some of the user's configuration. hotdesk does not
copy all of it: such files refer to programs that only exist on the host, or contain secrets.

Without any setting, a session gets:

- the user's identity and ignore rules for [Git](git.md)
- the settings and the login of the [agent](../agents/overview.md)
- the time zone, and the colours of the terminal. The language is not passed on, because the VM only has a
  neutral one

The user can add [files](files.md) and [variables](variables.md), and
[mount folders](../vm/mounts.md#other-folders).

## Secrets

An agent can read everything that reaches the VM. A file or a variable with a token hands this token to the
agent.

Claude cannot work without its login, so the VM gets
[the logins and keys that belong to Claude](../agents/claude/login.md). hotdesk does not hand over any other
credentials by itself, such as SSH keys.

It is [planned](../networking/secrets.md) that a VM can use a login without seeing it.

## Later

Users of Home Manager could describe their environment in the VM with the modules that they already have:
shell, editor, Git and settings of the agent. This would be built for Linux, so that programs in it work in
the VM. It would be a layer on top of the [image](../vm/image.md), so that the image stays the same for
everyone and the layer stays private. It would replace what hotdesk otherwise takes over from the host.
