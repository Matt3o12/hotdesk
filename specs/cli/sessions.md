# Running sessions

`hotdesk list` shows the sessions that are running: their name, project, profile, start time and
[ports](../networking/forwarding/overview.md), and the address of each port in the
[browser](../networking/forwarding/browser-names.md).

It never shows the arguments of an agent or a shell, because they can contain prompts or secrets. If it cannot
read a session, it says so and shows the others. Sessions that have crashed are found by
[`hotdesk doctor`](doctor.md).

## Names

Every session has a name, for example to forward a port of it. It comes from the project's folder. If a
running session already has this name, a number is added, such as `fix-login-2`. `--name` chooses another one:

```sh
hotdesk --name review claude
```

If a running session has the chosen name, this is an error. A name consists of lowercase letters, digits and
hyphens, so that it also works in the address of a website. A session keeps it until it ends.
