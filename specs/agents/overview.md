# Agents

hotdesk is designed to support multiple coding agents. Currently, it supports
[Claude Code](claude/overview.md).

Every agent integration follows the same model:

- Agent state lives on the host so logins and conversation history outlive disposable VMs.
- Only selected host environment variables are passed into the VM.
- The agent is informed that it is running inside a VM, what persists across sessions, and which extensions the
  user can enable.
- Multiple accounts and configurations are supported through [profiles](../configuration/profiles.md).

hotdesk [installs agents](installing.md) separately from the VM image and keeps them up to date. You can also choose
an exact version or your own Nix package.

## What is planned

[Antigravity](antigravity/overview.md), Google's agent for Gemini and Claude models, is the next agent.

## Later

- Support for additional coding agents
