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

## Short names

You can give a profile shorter aliases that are quicker to type:

```toml
[profiles.claude-second]
inherits = "claude"
aliases = ["second", "c2"]
```

With this, `hotdesk c2` and `hotdesk --profile c2 shell` behave the same as using `claude-second`. Because
Antigravity's own command is `agy`, `hotdesk agy` works out of the box too. You can also add aliases to the
built-in profiles.

Aliases only apply on the command line; everywhere else—in configuration files and in hotdesk's output—a profile
has a single canonical name. An alias cannot collide with a built-in command, another profile, or another alias,
or hotdesk fails at startup. The built-in `agy` alias is the one exception: if you define a profile named `agy`,
your profile takes precedence. Aliases are not inherited.

[`hotdesk storage delete`](../storage/cleanup.md) and [`hotdesk state delete`](../agents/state.md#deleting) also accept an
alias. If caches or a state of a former profile with that name are still stored, they mean those instead.

## The default profile

Running `hotdesk` without a profile name starts the default profile. By default, this is `claude`, or
`antigravity` if `claude` is disabled. You can set it to any profile, such as your work account:

```toml
default-profile = "claude-work"

[profiles.claude-work]
inherits = "claude"
```

Set `default-profile = false` to disable the default. Running `hotdesk` on its own then lists the available
profiles instead of starting a session, which is useful when you want to pick an account explicitly each time.
The same happens if both built-in profiles are disabled and no default is set. Setting `default-profile` to a
disabled profile is an error.

Like profiles themselves, `default-profile` is only allowed in the global configuration file, so a project cannot
choose which account you use. [Project groups](project-groups.md) apply to the default profile just as they do to
any other.

To pass arguments to the agent, name the profile explicitly (for example, `hotdesk claude --resume`). Otherwise,
hotdesk treats `--resume` as one of its own options.

A [plain shell](../cli/shell.md) installs the default profile's agent, but without its login.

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
accident. If all profiles for an agent are disabled, hotdesk no longer downloads it.

## Limiting a profile to projects

Use [project groups](project-groups.md) to restrict which projects a profile may run in—for example, to keep a
work account out of personal repositories or to isolate client projects.
