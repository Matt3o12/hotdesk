# Shell

`hotdesk shell` opens a shell inside the same VM environment an agent would get, with the same project, dev
shell tools, and caches. It is useful for debugging, trying commands interactively, or running a one-off
command:

```sh
hotdesk shell                        # open a shell
hotdesk shell git diff               # run a single command
hotdesk shell -c 'make && ./test'    # let Bash run a line of code
```

If the first word after `shell` starts with `-`, everything is passed to Bash unchanged. Otherwise, it is a command
with its arguments, which also arrive unchanged. The command has the same environment as the shell, and hotdesk
passes on its exit status. As in a shell, a script in the current folder needs its path: `hotdesk shell ./script.sh`.
`hotdesk bash` is another name for `hotdesk shell`.

[`hotdesk exec`](exec.md) does the same in a session that already runs.

By default, a plain shell receives no agent login, state, or environment variables, preventing accidental use
of the wrong account. If the configuration sets an agent variable, hotdesk warns that it is omitted. You can
still log in and start an agent manually inside the shell, and it will still be informed that it is running in
a VM. Only the [default profile's](../configuration/profiles.md#the-default-profile) agent is installed, using
that profile's configured version. If no default profile is configured, the shell starts without an agent.

## With a profile

```sh
hotdesk --profile claude-work shell
```

Passing `--profile` starts the shell with that [profile's](../configuration/profiles.md) login and environment
variables. Because you can run the agent from this shell, it is subject to the same [project
group](../configuration/project-groups.md) restrictions as the profile itself.
