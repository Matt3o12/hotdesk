# Names in the browser

With several sessions, it is hard to remember which one has which port. A website in a VM therefore also has
an address with the [name of the session](../../cli/sessions.md#names) and the port that its server uses in
the VM:

```
http://fix-login.hotdesk.localhost:3000
http://fix-login-2.hotdesk.localhost:3000
```

This works for every port that is [forwarded](overview.md), also if the session got another one on the host.
Browsers need no setup for it, and keep the cookies of each name apart. `http://hotdesk.localhost:3000` shows
all names that exist.

`hotdesk list` shows the right address. It has another port if a program that does not belong to hotdesk uses
the usual one, or if the user has chosen one with `hotdesk forward 8080:3000`.

## When a session ends

`localhost:3000` belongs to the session that got the port. When it ends, the names of the other sessions still
work, but `localhost:3000` does not silently lead to one of them. It shows that no session has the port. The
same session could get it back with `hotdesk forward`, and a new session gets the next free port and a name.

The port stays taken as long as a session has a name there, so that no other program can receive requests for
these names.

## Limits

- Only websites without HTTPS have names. Other programs do not say which name they mean, so they need the
  port.
- A website can set cookies for all names on purpose.
- Programs in other VMs can find out the names, as long as the [network](../overview.md) is not restricted.
  Other websites in the browser cannot.
- hotdesk refuses a request that could be understood in two ways if it mentions a name of hotdesk, so that it
  cannot reach the wrong session.
- If a session hangs, requests for it get an error after a few seconds, and are not carried out later. Other
  sessions are not blocked for long.

## Later

- Names for websites with HTTPS
