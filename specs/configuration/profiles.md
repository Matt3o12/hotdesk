# Profiles

A profile names an agent and its settings. `hotdesk claude` starts the profile `claude`, which is built in.
More profiles are useful for several accounts, such as one for work and a private one.

```toml
[profiles.claude]
enable = false

[profiles.claude-private]
inherits = "claude"
state = "~/.local/state/claude/private"

[profiles.claude-work]
inherits = "claude"
state = "~/.local/state/claude/work"
memory = "8G"

[profiles.claude-work.env]
ANTHROPIC_BASE_URL = "https://llm.example.com"
ANTHROPIC_AUTH_TOKEN = { file = "~/.secrets/llm-token" }
```

The user now starts `hotdesk claude-private` or `hotdesk claude-work`. The plain `claude` is disabled, so that
nobody starts it by accident.

Every other profile inherits from an existing one, which also says which agent it starts. It can change every
setting that a configuration file has, except for profiles and groups. A disabled profile can still be
inherited from. A profile cannot have the name of a [command](../cli/overview.md#commands).

A mistake in a profile is an error for every session, also for those that do not use it.

## Separate accounts

`state` is the folder in which the agent keeps its login and its history. Each account needs its own. Without
`state`, a new profile uses the agent's usual folder, and so the login that is there.

A new profile also gets none of the host's variables for the agent, such as an address or a token, because
they could belong to another account. It only gets those that the configuration names, each by its full name.
A pattern such as `ANTHROPIC_*` has no effect here. hotdesk says so, and also if a variable should be
[passed on](../host-configuration/variables.md) that the host does not have.

The built-in `claude` behaves like Claude on the host and uses its [folder](../agents/claude/overview.md) and
its [variables](../agents/claude/login.md).

[Project groups](project-groups.md) limit a profile to certain projects.
