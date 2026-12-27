# Agents

hotdesk is designed to support multiple coding agents. Currently, it supports
[Claude Code](claude/overview.md).

Every agent integration follows the same model:

- Agent state lives on the host so logins and conversation history outlive disposable VMs.
- Only selected host environment variables are passed into the VM.
- The agent is informed that it is running inside a VM, what persists across sessions, and which extensions the
  user can enable.
- Multiple accounts and configurations are supported through [profiles](../configuration/profiles.md).

You can [choose the version](installing.md) of an agent with a Nix package. It is planned to download agents as well,
so that the VM image contains none.

## Later

- Support for additional coding agents
