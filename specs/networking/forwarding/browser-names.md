# Names in the browser

When several sessions run at once, remembering which port belongs to which session gets tedious. Every
[forwarded](overview.md) HTTP server therefore also gets a browser URL using the
[session name](../../cli/sessions.md#names) and the server's VM port:

```
http://fix-login.hotdesk.localhost:3000
http://fix-login-2.hotdesk.localhost:3000
```

This works for every forwarded port, even when a session was assigned a fallback port on the host. Modern
browsers resolve `*.localhost` with no setup and isolate cookies per subdomain. Opening
`http://hotdesk.localhost:3000` lists all active session URLs on that port.

`hotdesk list` prints the exact URL for each port. The port in the URL differs from the VM port if a
non-hotdesk process already occupies the default port, or if you explicitly mapped another host port (for
example, `hotdesk forward 8080:3000`).

## When a session ends

Plain `localhost:3000` points to the session that originally claimed the port. When that session exits, other
sessions' named URLs keep working, while `localhost:3000` does not silently switch to another session—instead,
it reports that no session owns the port. A session can reclaim it with `hotdesk forward`, and a new session
started later gets the next free port plus its own named URL.

hotdesk keeps the port bound as long as any session has a named URL on it, preventing another host process from
hijacking requests meant for those names.

## Limits

- Browser names only work for plain HTTP. Non-HTTP protocols do not send a hostname, so clients must connect by
  port number.
- A web app can deliberately set cookies scoped across all `.hotdesk.localhost` subdomains.
- Processes in other VMs can discover active session names until the [network](../overview.md) is restricted;
  other websites open in your browser cannot.
- hotdesk rejects ambiguous HTTP requests that reference a hotdesk hostname so they cannot be misrouted to the
  wrong session.
- If a session hangs, requests to it fail after a few seconds and are not replayed later, keeping other sessions
  responsive.
- A request that arrives at the very moment when the session that holds the port ends can fail, and works when it
  is repeated.

## Later

- Browser names for HTTPS servers
