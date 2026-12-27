# Shell

`hotdesk shell` opens a shell inside the same VM environment an agent would get, with the same project, dev
shell tools, and caches. It is useful for debugging, trying commands interactively, or running a one-off
command:

```sh
hotdesk shell
hotdesk shell -c 'make test'
```

Everything after `shell` is passed to the shell unchanged. `hotdesk bash` is another name for the same command.

[`hotdesk exec`](exec.md) opens a shell in a session that already runs.

By default, a plain shell receives no agent login, state, or environment variables, preventing accidental use
of the wrong account. If the configuration sets an agent variable, hotdesk warns that it is omitted. You can
still log in and start an agent manually inside the shell, and it will still be informed that it is running in
a VM. Only Claude Code is installed there, in the version of the built-in profile.

## With a profile

```sh
hotdesk --profile claude-work shell
```

Passing `--profile` starts the shell with that [profile's](../configuration/profiles.md) login and environment
variables. Because you can run the agent from this shell, it is subject to the same [project
group](../configuration/project-groups.md) restrictions as the profile itself.
