# Claude Code

`hotdesk claude` starts Claude Code with the user's own login, settings and history. Sessions can be continued
in another VM or on the host.

For this, the VM uses Claude's configuration folder on the host. A [profile](../../configuration/profiles.md)
can name one with `state`. Otherwise, the built-in `claude` uses the folder in `CLAUDE_CONFIG_DIR` or
`~/.claude`, and all other profiles use `~/.claude`. A missing folder is created. The folder cannot be reached
through a link that the VM could change.

- [Login](login.md) says how Claude gets its account.
- [Settings](settings.md) says which settings of the user apply.
- [Trust](trust.md) says when Claude asks whether the user trusts a project.

## Limits

The agent can write to the folder. It can read the whole history, and change what later sessions load, also on
the host. A [profile](../../configuration/profiles.md) with a folder of its own keeps the sessions in VMs
apart from the host.

Several sessions at once can overwrite each other's state. This is accepted for now.

Without `state` or `CLAUDE_CONFIG_DIR`, Claude also uses the file `~/.claude.json`. The VM only gets a copy of
it, which may contain keys, and what Claude changes there is lost. Otherwise, this file is in the
configuration folder and nothing is lost.
