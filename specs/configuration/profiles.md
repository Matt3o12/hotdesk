# Profiles

A profile defines a named way to launch an agent with specific settings. `hotdesk claude` and `hotdesk
antigravity` run the built-in profiles. Additional profiles are useful whenever a single setup is not enough:

- multiple accounts or subscriptions, such as a backup subscription when the primary hits a rate limit, or
  separate work and personal accounts
- alternative API endpoints, such as a company LLM gateway or a cloud provider
- different VM settings for the same agent, such as a larger VM for heavy builds

```toml
[profiles.claude-second]
inherits = "claude"
state = "~/.local/state/claude/second"

[profiles.claude-gateway]
inherits = "claude"
state = "~/.local/state/claude/gateway"
memory = "8G"

[profiles.claude-gateway.env]
ANTHROPIC_BASE_URL = "https://llm.example.com"
ANTHROPIC_AUTH_TOKEN = { file = "~/.secrets/llm-token" }
```

With this configuration, you can run `hotdesk claude`, `hotdesk claude-second`, or `hotdesk claude-gateway`.

Every custom profile must inherit from an existing one, which determines which agent it runs: in the end, it
goes back to `claude` or `antigravity`. A profile can override any setting allowed in a configuration file
except profiles and project groups. Profile names cannot collide with built-in
[commands](../cli/overview.md#commands), and `claude` and `antigravity` cannot inherit from another profile.

An invalid profile fails startup for every session, even sessions using a different profile.

## Separate accounts

`state` sets the folder where the agent stores its login and conversation history. Give each account its own
`state` folder. Without `state`, a profile falls back to the agent's default folder and shares whatever login
is stored there. A state can also be [for VMs only](../agents/state.md), so that the agent on the host never
loads what a VM has changed.

Custom profiles do not inherit agent-related environment variables (such as API URLs or tokens) from the host,
preventing credentials from leaking across accounts. They only receive variables explicitly named in the
configuration. Wildcard patterns such as `ANTHROPIC_*` do not match agent variables; hotdesk warns if you try,
and also warns if a [forwarded variable](../host-configuration/variables.md) is unset on the host.

The built-in profiles mirror running the agent directly on the host, using its default state folder and
environment variables ([Claude](../agents/claude/login.md#variables),
[Antigravity](../agents/antigravity/login.md#variables)).

## Instructions

A profile can use [other global instructions](../agents/instructions.md) in the VM than on the host.

## Agent version

A profile can also [choose the version](../agents/installing.md#choosing-one) of its agent.

## Disabling a profile

```toml
[profiles.claude]
enable = false
```

A disabled profile cannot be launched, though other profiles can still inherit from it. Disabling a built-in
profile is useful when you want every session to name an explicit account so you never launch the wrong one by
accident. If all profiles for Claude Code are disabled, hotdesk no longer downloads it, not even for a
[plain shell](../cli/shell.md).

## Limiting a profile to projects

Use [project groups](project-groups.md) to restrict which projects a profile may run in—for example, to keep a
work account out of personal repositories or to isolate client projects.
