# Port forwarding

A server that an agent starts, such as a web application on port 3000, only exists in the VM. Port forwarding
makes it available on the host, so that the user can open it.

The configuration does this for every session:

```toml
[ports]
web = 3000
```

A command does it for a session that is already running, until Ctrl-C or the end of the session:

```sh
hotdesk forward 3000                  # the same port on the host, or the next free one
hotdesk forward 8080:3000             # port 8080 on the host, or an error if it is taken
hotdesk forward --vm fix-login 3000   # for another session than that of the current project
```

If the project has several sessions, `hotdesk forward` asks which one is meant.

## Which port a session gets

The first session gets the port. If it is taken, by another session or any other program, hotdesk uses the
next free one and says which. [`hotdesk list`](../../cli/sessions.md) shows all of them. With several
sessions, it is easier to use [names](browser-names.md) for websites. If a project uses names of its own, such
as `http://shop.localhost:3000`, it can have a port [for itself](exclusive-ports.md).

A port that is not possible does not prevent a session, and hotdesk only says why. Most ports below 1024 need
special rights on the host, but `hotdesk forward 8080:80` works.

Forwarding works for everything that uses TCP, such as databases. The server can start later, and may only
listen on `localhost` in the VM.

## Who can use a port

No other computer can reach the port, but every program on the host can. As long as the
[network](../overview.md) is not restricted, this includes programs in other VMs.

Only the user can forward a port, with the command or the
[configuration](../../configuration/overview.md#protection-against-agents). Nothing in a VM can ask for it,
and no other user of the host can.

While hotdesk has a port, no other program on the host can take it.
