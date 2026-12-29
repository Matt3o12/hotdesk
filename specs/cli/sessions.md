# Running sessions

`hotdesk list` displays all active sessions: their name, project, profile, start time,
[forwarded ports](../networking/forwarding/overview.md), and a
[URL for the browser](../networking/forwarding/overview.md#in-the-browser) for each port. hotdesk does not know
what a port is used for, so it also prints a URL for a database. A port that is
[open to your network](../networking/forwarding/overview.md#reaching-a-port-from-other-devices) is shown with its
address, such as `0.0.0.0:3000:3000`.

It never displays the arguments passed to an agent or shell, because they may contain prompts or secrets. If
one session cannot be inspected, `list` reports the error and still shows the rest. Leftover state from crashed
sessions is detected by [`hotdesk doctor`](doctor.md).

## Names

Every session gets a name, used in commands such as `hotdesk forward` and in browser URLs. By default, the name is
derived from the project folder. If another running session already has that name, a numeric suffix is added
(for example, `fix-login-2`). Use `--name` to pick a custom name:

```sh
hotdesk --name review claude
```

Choosing a name that is already in use by a running session fails with an error. Names consist of lowercase
letters, digits, and hyphens so they are valid hostnames. A session keeps its name until it ends.
