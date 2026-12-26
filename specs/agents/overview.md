# Agents

hotdesk is made for several coding agents. So far, it supports [Claude Code](claude/overview.md).

This is the same for every agent:

- Its state is on the host, so that its login and its history outlive the VM.
- It only gets chosen environment variables of the host.
- It is told that it runs in a VM, what is kept after the session, and what the user can switch on.
- It can be used with several accounts, through [profiles](../configuration/profiles.md).

## Later

- Other agents
