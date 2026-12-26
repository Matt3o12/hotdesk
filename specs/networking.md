# Networking

A VM has no network card. All its traffic goes through hotdesk on the host.

This starts faster than a virtual network, does not depend on the host's address assignment, works with the host's VPN,
and gives us one place to control access.

| Part                                | State                                                          |
| ----------------------------------- | -------------------------------------------------------------- |
| [Open network](#open-network)       | Works. A VM reaches everything that the host can reach         |
| [Port forwarding](#port-forwarding) | Works, from the host to a VM                                   |
| [Network sandbox](#network-sandbox) | **Not built.** Allowed hosts, logins, and services of the host |

## Open network

- **Everything is allowed.** This includes the local network, the VPN and services on the host itself, many of which have
  no password. Until there is a [sandbox](#network-sandbox), hotdesk isolates files and processes but not the network.
- **Programs need no special support**, and find the network ready when they start.
- **Host names are resolved on the host.** This includes names that only its VPN or its local network knows.
- **Only TCP works.** UDP and ping do not, and the VM's DNS only answers questions for addresses.
- **Connections behave like those of the host.** They can be idle for as long as both sides want, and either side can finish
  sending first. Only after that, a long silence ends them.
- **A connection that breaks does not look complete**, so that nobody takes half a download for a whole one. This only holds
  for programs that use the proxy settings of the VM. For others, a break looks like a normal end.
- **Only programs that use these settings learn why a connection fails.** For others, every name seems to exist, and a
  connection that fails is closed right after it was opened.
- **The number of connections at the same time is limited.** Further ones wait. On Linux, some can fail if a VM opens very
  many at once.
- **`localhost` is the VM**, not the host.
- **A proxy of the host is not used.** hotdesk makes all connections directly, and says so if the environment names a proxy.
  A computer that needs one to reach the internet has no internet in the VM.
- **Each VM has its own network, which ends with the session.** No other VM or user can use it. If it cannot start, the session
  ends with an error.

## Port forwarding

A server that an agent starts, for example a web application on port 3000, only exists inside the VM. Port forwarding lets
the host open it, under a port or a name.

### Ports on the host

A port can be made available while a session runs, with `hotdesk forward 3000`, or always, in the configuration:

```toml
[ports]
web = 3000
```

- **The first session gets the port.** If it is taken, by another session or any other program, hotdesk uses the next free
  one and says which. [`hotdesk list`](cli.md#running-sessions) shows them all.
- **`hotdesk forward 8080:3000` chooses the port on the host.** If that one is taken, it is an error, because somebody
  relies on it.
- **`hotdesk forward` means the session of the current project.** If there are several, it asks which one, and `--vm NAME`
  answers that in advance.
- **Forwarding ends with the command or the session**, together with all open connections.
- **It works for everything that uses TCP**, such as databases, and also if the server only listens on the VM's own
  `localhost` or starts later.
- **A port that is not possible does not prevent a session.** hotdesk only says why. Most ports below 1024 need special
  rights on the host, but `hotdesk forward 8080:80` works.

Who can use a port:

- **Only the host itself can reach it**, no other computer. From elsewhere, SSH to the host can forward it further.
- **It is open for every program on the host.** As long as VMs have an [open network](#open-network), this includes programs
  in other VMs.
- **`localhost` never leads to two programs.** hotdesk only takes a port that nothing else on the host uses, and then keeps
  others away from it.
- **Only the user can open a port**, with a command or with the configuration, which
  [no VM can change](configuration.md#out-of-reach-of-every-vm). Nothing in a VM can ask for it.
- **Only commands of the same user reach a session.** There is no service in the background.

### Names in the browser

With several agents, nobody wants to remember which one has which port. The [name of a
session](cli.md#running-sessions) therefore leads to it, with the port that its server has in the VM:

```
http://fix-login.hotdesk.localhost:3000
http://fix-login-2.hotdesk.localhost:3000
```

- **It works for each port that is forwarded**, and for no other, also if the session got another one on the host.
- **If another program has the port, the name works with the port that the session got instead**, such as
  `http://fix-login.hotdesk.localhost:3001`. The same goes for a port that the user has chosen with `hotdesk forward`.
- **Browsers need no setup for such names**, and keep the cookies of each apart. Ports of `localhost` share theirs. A website
  can still set cookies for all names on purpose.
- **Only websites without HTTPS have names.** Other programs do not say which name they mean, so they need the port.
- **`localhost:3000` stays with the session that got the port.** When that session ends, the names of the others go on
  working, but `localhost:3000` never silently leads to another agent. It says that no session has the port. The same session
  can get it back with `hotdesk forward`. A new session gets the next free port and a name.
- **The port stays taken as long as a session has a name there**, so no other program can get the requests for these names.
- **`http://hotdesk.localhost:3000` shows the names that exist**, and so does an unknown name. A request under the name of
  another website never does, because that website could read the answer. Programs in a VM can learn the names as long as the
  network is [open](#open-network).
- **The first request decides for the whole connection**, and then nothing looks into it any more. So everything works that
  the server can do, such as WebSockets. Browsers never use a connection for two names. Requests that could be understood
  in two ways are refused if they mention a name of hotdesk.
- **A session that hangs or is too busy does not block the others for long.** Requests for it get an error after a few
  seconds, and it does not carry them out later.

### Exclusive ports

Some projects already use names of their own, often several on one port, such as `http://shop.localhost:3000` and
`http://api.localhost:3000`. Then a port can belong to one session alone:

```toml
[ports]
web = { port = 3000, exclusive = true }
```

- **hotdesk does not look at requests**, and passes on everything, whatever name it was opened with. Names that end with
  `.localhost` need no setup in browsers. Others have to lead to this computer, which hotdesk does not set up.
- **No session has a name there**, not even the one with the port. Another one that wants the same port gets the next free
  one, and its name works with that.
- **Nobody takes the port over.** It is free as soon as the session ends, and the next one can have it.
- **If the port is taken**, also by the name of another session, hotdesk uses the next free one, as always. The message is
  important here, because the project's own names still lead to the old number.
- **`hotdesk forward --exclusive 3000` does the same** until it ends. If the session already has this port in the usual way,
  that is an error.

Without this, such names also reach the session that got the port, because only those below `hotdesk.localhost` belong to
hotdesk. But they lead nowhere once this session has ended and others still have their names there.

## Network sandbox

_Milestone "Network sandbox"._ **Nothing in this section exists yet.** It says what is agreed, and the details are designed with
the milestone.

- **Only allowed host names can be reached.** The list comes from the configuration, with
  defaults for the agent itself.
- **The resolved address is checked too**, so that an allowed name cannot lead to the host
  or the local network. Internal servers have to be allowed explicitly.
- **Blocked attempts are visible** to the user, and allowing a host should be easy. How this
  looks is open. The agent must not be able to approve anything.
- **Limits:** an agent can still send data to any allowed service. An allowlist makes leaks
  harder and does not prevent them.

### Logins

The proxy will be able to add a login to requests, so that programs in the VM use a service without having the secret.
**Nix is the first that needs this**, for [binary caches](extensions.md#logins-for-binary-caches) that are not public.
Registries for Docker come later.

- **The proxy has to open encrypted connections for this.** It does so only for hosts with a login, and the VM trusts it
  for that. All other connections stay encrypted from the program to the server.
- **It adds the whole login itself.** A placeholder in the VM that it replaces would not be enough, because programs such
  as Nix encode a login before they send it.
- **Only the exact host from the configuration gets the login**, only over an encrypted connection, and only after the
  proxy has checked the server's certificate. If the server redirects to another host, that one does not get it.
- **Binary caches in the configuration are allowed hosts by default.** One that redirects downloads to another host
  needs that host to be allowed as well.

### From the VM to the host

A special name stands for the host, limited to chosen ports. Example: a database that runs on the host. This comes with
the sandbox, because it needs the same rules.

## Later

- Use the proxy of a host that needs one
- Names in the browser for websites with HTTPS
- Connections between VMs, under the same rules
