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
hotdesk forward 3000                  # let hotdesk choose the host port, preferably 3000
hotdesk forward 8080:3000             # use host port 8080, failing if it is already in use
hotdesk forward --vm fix-login 3000   # target a specific running session
```

If the current project has multiple running sessions, `hotdesk forward` prompts you to choose one.

Port forwarding works for any TCP protocol, including HTTPS and databases. The server inside the VM can start
after the forward is set up and may bind solely to `localhost`.

## Which port a session gets

Each host port belongs to exactly one session. Unless you choose the host port yourself, hotdesk uses the first
one that it can get:

1. the same port as in the VM
2. one of the next 10 ports
3. a random free port

If that is not the same port as in the VM, hotdesk says so. [`hotdesk list`](../../cli/sessions.md) shows the
ports of all sessions. Ports below 1024 often require elevated permissions on the host, so a server on port 80
usually gets another one.

A session keeps its port until the forward ends, even if the port it would have preferred becomes free in the
meantime. To get that one as well, ask for it explicitly, for example with `hotdesk forward 3000:3000`.

A port that cannot be forwarded does not prevent a session from starting; hotdesk reports the reason and
continues.

## In the browser

`http://localhost:3000` works, but browsers share the cookies of `localhost` between all of its ports. Logging in
to the app of one session can therefore log you out of the same app in another. `hotdesk list` avoids this by
printing a URL with the [session name](../../cli/sessions.md#names):

```
http://fix-login.localhost:3000
http://fix-login-2.localhost:3001
```

Browsers lead every name ending in `.localhost` to your own computer without any setup, and keep the cookies of
each name apart. The port alone decides which session you reach; the name does not. Always use the two together
as `hotdesk list` prints them.

Some development servers only accept names they know and have to be configured to allow this one. Tools other than
browsers may not resolve such names; use `localhost` there.

## Projects with their own subdomains

Some web projects route by subdomain, such as `http://shop.localhost:3000` and `http://api.localhost:3000`. This
works on every forwarded port, because hotdesk passes each request on unchanged. Names that do not end in
`.localhost` must already resolve to the host; hotdesk does not edit `/etc/hosts` or DNS.

If the port of such a project is already taken, the session gets another one. The project is then available at
`http://shop.localhost:3001`, for example, while port 3000 still leads to whoever has it. Links and settings of
the project that contain a fixed port number do not follow. To work on two sessions of such a project at once,
the project has to allow a different port.

## When a session ends

Its ports are free again immediately, and hotdesk does not give them to another running session. From then on,
any program on the host can use them, and so can a session that starts later. A browser tab that is still open
may then reach a different server and send it the cookies of the old one.

## Reaching a port from other devices

By default, only your own computer can reach a forwarded port. To open one to your network, put an address in
front of both ports:

```sh
hotdesk forward 0.0.0.0:3000:3000       # all IPv4 addresses of your computer
hotdesk forward 192.168.1.20:3000:3000  # only this one
```

`localhost` keeps working as well. hotdesk prints a warning, because anyone on the network can then use the server
in the VM. Configuration files cannot do this, so a port is never opened to the network by accident. Only IPv4
addresses are supported.

## Who can use a port

Unless you [open it to your network](#reaching-a-port-from-other-devices), a forwarded port is bound to loopback,
so no other machine on the network can reach it, though any process on the host can. Until the
[network](../overview.md) is restricted, that includes processes in other VMs.

Websites that are open in your browser can also send requests to a forwarded port. hotdesk does not check which
name or website a request comes from. As with any development server on your computer, protection against this
is up to the server in the VM.

Only the user can forward ports—via `hotdesk forward` or the
[configuration](../../configuration/overview.md#protection-against-agents). Nothing inside a VM and no other
host user can request a forward.

While a session holds a port, no other program can use it on `localhost`.
