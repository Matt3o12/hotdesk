# Networking

A VM has no network card. All traffic goes through the hotdesk process on the host.

This starts faster than a virtual network, does not depend on the host's address
assignment, works with the host's VPN, and gives us one place to control access.

## Open network

_Milestone "Network"._ Before it, VMs have no network at all.

- **Everything is allowed.** hotdesk passes on every connection the host can make.
- **Programs need no special support.** Those that understand proxy settings use the proxy
  directly, and a tunnel in the VM catches the rest.
- **Host names are resolved outside the VM**, as the host does it for itself. This includes names that
  only its VPN or its local network knows.
- Only TCP works. UDP and ping do not.
- **Connections behave like those of the host.** They can be idle for as long as both sides want. Either
  side can finish sending first, and what the other one sends after that still arrives completely, even if
  it closes the connection right away. Once one side has finished, half an hour of silence ends them. If a
  host has IPv6 and IPv4 addresses, the VM reaches it over whichever works.
- **A connection that breaks does not look complete.** If it is reset on one side, or something in between
  fails, the other side sees a reset too, after the data that came before. So a program that is still
  sending gets a short answer that the server gave before it closed the connection. A long one can be cut
  off, as on the host. On macOS, a program that leaves megabytes of an answer unread while it sends does
  not learn of the reset before it reads them or closes the connection.
  Only for programs that do not use the proxy, a reset still looks like a normal end, in both directions.
- **Programs that use the proxy learn why a connection fails.** For others, every name seems to exist,
  and a connection that fails is closed right after it was opened.
- **The VM's DNS only knows addresses.** Other questions, for example for mail servers, have no answer.
- **Programs start when the network is ready**, so the first connection never fails because it came too
  early.
- **The network ends with the session**, and no other VM or user can use it.

hotdesk makes all connections directly. It does not use a proxy that is set up on the host, and says so
if the environment names one. Settings for a proxy are not passed on either. A computer that needs one to
reach the internet has no internet in the VM.

`localhost` always is the VM, also for programs that only ask the DNS. A setting that means the host with it, such as the address of a local
server for Claude's API, does not work, and hotdesk warns about the most likely one.

The number of connections at the same time is limited. Further ones wait. On Linux, some of them fail instead if
a VM opens very many at once.

If the network of a VM cannot start, hotdesk ends the VM and says why. No program runs without it.

This also gives the VM access to the local network, the VPN and services on the host
itself, many of which have no password. Until there is an allowlist, hotdesk isolates files
and processes but not the network.

## Port forwarding

_Milestone "Port forwarding"._ A server that an agent starts, for example a web application on
port 3000, only exists inside the VM. Without help, a browser on the host cannot open it.

It comes in three steps: a [list of the running sessions](cli.md#running-sessions) with a name for each, ports on the
host, and names in the browser.

### Ports on the host

A port can be made available while a session runs, with `hotdesk forward 3000`, or always, in the configuration:

```toml
[ports]
web = 3000
```

- **Only the host itself can reach it**, no other computer. From elsewhere, SSH to the host can forward it further.
- **`localhost` never leads to two programs.** hotdesk takes a port only if nothing else on the host uses it, for IPv4 or for
  IPv6. As long as it is open, no other program can listen there for `localhost` or for all addresses, and on macOS
  possibly not for the computer's network address either.
- **The first session gets the port.** If it is taken, by another session or any other program, hotdesk uses the next
  free one and says which, who has the port if it is another session, and under which [name](#names-in-the-browser) a
  browser finds it. `hotdesk list` shows them all. A port in the configuration never takes the place of another one there
  that is free.
- **A port that is not possible does not prevent a session.** hotdesk only says why. That is so for most ports below 1024,
  which need special rights on the host. `hotdesk forward 8080:80` works.
- **`hotdesk forward 8080:3000` chooses the port on the host.** If that one is taken, it is an error, because somebody
  relies on it.
- **`hotdesk forward` means the session of the current project.** If there are several, it asks which one, and `--vm NAME`
  answers that in advance. It runs until Ctrl-C or until the session ends. If the chosen session has ended in the
  meantime, it is an error, also if another one has the same name by then.
- **It works for everything that uses TCP**, such as databases, and also if the server in the VM only listens on the VM's own
  `localhost` or starts later. Until then, connections fail at once.
- **Only the user can open a port**, with a command or with the configuration, which
  [no VM can change](configuration.md#out-of-reach-of-every-vm). Nothing in a VM can ask for it.
- **An open port is open for every program on the host.** As long as VMs have an [open network](#open-network), this
  includes programs in other VMs.
- **Forwarded connections do not take places away from the network of the VM.** Their number has its own limit, and further
  ones wait, as many as the system allows.
- **Forwarding ends with the command or the session**, together with all connections that are still open or
  just being opened.

There is no service in the background. Each session can be reached by commands of the same user, and by nobody else. If it
belongs to another version of hotdesk that does not understand a command, the command says so. The
[network sandbox](#network-sandbox) can use the same way.

### Names in the browser

With several agents, nobody wants to remember which one has which port. The name of a session therefore leads to it, with
the port that its server has in the VM:

```
http://fix-login.hotdesk.localhost:3000
http://fix-login-2.hotdesk.localhost:3000
```

- **It works for each port that is forwarded**, also if the session got another one on the host. `hotdesk list` shows the
  addresses.
- **Browsers need no setup for such names**, and keep the cookies of each apart. Ports of `localhost` share theirs. A website
  can still set cookies for all names on purpose.
- **Only websites have names.** Other programs do not say which name they mean, so they need the port.
- **`localhost:3000` stays with the session that got the port.** When that session ends, the names of the others go on
  working, but `localhost:3000` does not silently lead to another agent. It says that no session has the port. The same
  session can get it back with `hotdesk forward`, and nobody else can.
- **The port stays taken as long as a session has a name there**, also if the first one crashes. No other program can get
  the requests for these names. So a new session gets the next free port and a name.
- **If another program has the port, the name works with the port that the session got instead**, such as
  `http://fix-login.hotdesk.localhost:3001`. The same goes for a port that the user has chosen with `hotdesk forward`. A
  hotdesk without names counts as another program.
- **An unknown name is answered with the names that exist.** A request under the name of another website is not, because that
  website could read the answer. Programs in a VM can learn the names of all sessions as long as the network is
  [open](#open-network).
- **Connections that say nothing do not block the names.** If there are too many, those that have been silent for the longest
  time are broken off. If a session has too many connections of its own, or does not answer, a request with its name waits
  a few seconds and then gets an error. The session does not carry it out later.
- **Requests without a name wait for a place**, like all [forwarded connections](#ports-on-the-host). If there are far too
  many, for example because a server hangs, the names of others on this port have to wait as well, but only for some
  seconds. Then those that have waited for the longest time are broken off.
- **The first request decides for the whole connection**, and then nothing looks into it any more. So everything works that
  the server can do, such as WebSockets. Browsers never use a connection for two names. Requests that could be understood
  in two ways are refused if they mention a name of hotdesk.
- **A name only leads to ports that the user has opened** in that session.
- **A name does not make a connection slower**, because each session serves its own connections. Only if the client waits for
  the server to speak first, as with some databases, a connection takes a few milliseconds longer to open.
- Websites with HTTPS may follow later.

### Exclusive ports

Some projects already use names of their own, often several on one port, such as `http://shop.localhost:3000` and
`http://api.localhost:3000`. Then a port can belong to one session alone:

```toml
[ports]
web = { port = 3000, exclusive = true }
```

- **hotdesk does not look at requests**, and passes on everything, whatever name it was opened with. Names that end with
  `.localhost` need no setup in browsers. Others have to lead to this computer, which hotdesk does not set up.
- **No other session gets a name there**, and the session has none for this port either. Another one that wants the same
  port gets the next free one, and its name works with that.
- **Nobody takes the port over.** It is free as soon as the session ends, and the next one can have it.
- **If the port is taken**, also by the name of another session, hotdesk uses the next free one, as always. The message is
  important here, because the project's own names still lead to the old number.
- **`hotdesk forward --exclusive 3000` does the same** until it ends. If the session already has this port in the usual way,
  that is an error.

Without this, such names also reach the session that got the port, because only those below `hotdesk.localhost` belong to
hotdesk. But they lead nowhere once this session has ended and others still have their names there.

### From the VM to the host

A special name stands for the host, limited to chosen ports. Example: a database that runs on the host. This comes with
the network sandbox, because it needs the same rules.

## Network sandbox

_Milestone "Network sandbox"._

- **Only allowed host names can be reached.** The list comes from the configuration, with
  defaults for the agent itself.
- **The resolved address is checked too**, so that an allowed name cannot lead to the host
  or the local network. Internal servers have to be allowed explicitly.
- **Blocked attempts are visible** to the user, and allowing a host should be easy. How this
  looks is open. The agent must not be able to approve anything.
- **Limits:** an agent can still send data to any allowed service. An allowlist makes leaks
  harder and does not prevent them.

### Logins

The proxy can add a login to requests, so that programs in the VM use a service without having the secret. **Nix is the
first that needs this**, for [binary caches](extensions.md#nix) that are not public. Registries for Docker come later.

- **The proxy has to open encrypted connections for this.** It does so only for hosts with a login, and the VM trusts it
  for that. All other connections stay encrypted from the program to the server.
- **It adds the whole login itself.** A placeholder in the VM that it replaces would not be enough, because programs such
  as Nix encode a login before they send it.
- **Only the exact host from the configuration gets the login**, only over an encrypted connection, and only after the
  proxy has checked the server's certificate. If the server redirects to another host, that one does not get it.
- **Binary caches in the configuration are allowed hosts by default.** One that redirects downloads to another host
  needs that host to be allowed as well.

The details are designed with this milestone.

## Later

- Use the proxy of a host that needs one
- Connections between VMs, under the same rules
