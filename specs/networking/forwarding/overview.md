# Port forwarding

A server started inside a VM—such as a web app on port 3000—is only reachable inside that VM by default. Port
forwarding exposes it on the host so you can open it in your browser or connect with local tools.

Configure ports in a config file to forward them automatically for every session:

```toml
[ports]
web = 3000
```

Or forward a port dynamically for an already-running session until Ctrl+C or session exit:

```sh
hotdesk forward 3000                  # bind the same port on the host, or the next free one
hotdesk forward 8080:3000             # bind host port 8080 explicitly, failing if already in use
hotdesk forward --vm fix-login 3000   # target a specific running session
```

If the current project has multiple running sessions, `hotdesk forward` prompts you to choose one.

## Which port a session gets

The first session to request a port gets it. If that port is already taken (by another session or any host
process), hotdesk picks the next available port and reports it. [`hotdesk list`](../../cli/sessions.md) shows
all active forwards. When running multiple sessions, [browser names](browser-names.md) are usually easier to
remember than port numbers. Projects that rely on custom subdomains (such as `http://shop.localhost:3000`) can
claim an [exclusive port](exclusive-ports.md).

A port that cannot be bound does not prevent a session from starting; hotdesk reports the reason and continues.
Privileged ports below 1024 typically require elevated permissions on the host, though mapping to an
unprivileged host port (such as `hotdesk forward 8080:80`) works normally.

Port forwarding works for any TCP protocol, including databases. The server inside the VM can start after the
forward is set up and may bind solely to `localhost`.

## Who can use a port

Forwarded ports are bound to loopback, so no other machine on the network can reach them, though any process on
the host can. Until the [network](../overview.md) is restricted, that includes processes in other VMs.

Only the user can forward ports—via `hotdesk forward` or the
[configuration](../../configuration/overview.md#protection-against-agents). Nothing inside a VM and no other
host user can request a forward.

While hotdesk holds a port, no other process on the host can bind to it.
