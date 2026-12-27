# Agents

hotdesk is designed to support multiple coding agents. Currently, it supports
[Claude Code](claude/overview.md).

Every agent integration follows the same model:

- Agent state lives on the host so logins and conversation history outlive disposable VMs.
- Only selected host environment variables are passed into the VM.
- The agent is informed that it is running inside a VM, what persists across sessions, and which extensions the
  user can enable.
- Multiple accounts and configurations are supported through [profiles](../configuration/profiles.md).

It is planned to [install agents](installing.md) separately from the VM image, so that you choose their version.

## Later

- Support for additional coding agents
