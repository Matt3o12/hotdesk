# Shell

`hotdesk shell` opens a shell in the VM that an agent would get, with the same project, tools and caches. It
is useful to try something by hand or to run a single command:

```sh
hotdesk shell
hotdesk shell -c 'make test'
```

Everything after `shell` goes to the shell unchanged.

A plain shell gets no login, no state and no variables of any agent, so that nobody uses the wrong account by
accident. If the configuration sets such a variable, hotdesk says that it leaves it out. The user can still
log in and start an agent by hand, which is then told about the VM as usual.

## With a profile

```sh
hotdesk --profile claude-work shell
```

This opens the shell with the login and the variables of a [profile](../configuration/profiles.md). The user
can start the agent in it, so it is only allowed in the same
[project groups](../configuration/project-groups.md) as the profile.
