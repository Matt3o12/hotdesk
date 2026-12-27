# Host configuration

Tools inside the VM behave predictably when they inherit a minimal slice of the user's host setup. hotdesk does
not copy the entire host environment, because host config files often reference host-only binaries or contain
secrets.

By default, every session receives:

- the user's [Git](git.md) identity and global ignore rules
- the [agent's](../agents/overview.md) settings and login
- the host time zone and terminal colour settings (locale is not forwarded, because the VM uses a neutral
  locale)

You can pass additional [files](files.md), [environment variables](variables.md), and
[mounted folders](../vm/mounts.md#other-folders) through configuration.

## Secrets

An agent can read anything placed inside its VM. Any file or environment variable containing a token exposes
that token to the agent.

Because an agent cannot run without credentials, the VM receives its logins and keys
([Claude](../agents/claude/login.md), [Antigravity](../agents/antigravity/login.md)). hotdesk never forwards
other host credentials—such as SSH keys—automatically.

A planned feature will let a VM [use credentials without seeing them](../networking/secrets.md).

## Later

Home Manager users could describe their VM environment using the modules they already maintain (shell, editor,
Git, and agent settings), built for Linux so referenced binaries work inside the VM. This would be layered on
top of the shared [base image](../vm/image.md)—keeping the base image generic and the user layer private—and
would replace the host settings hotdesk otherwise copies.
