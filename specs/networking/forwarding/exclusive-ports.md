# Exclusive ports

Some web projects route by custom subdomains—such as `http://shop.localhost:3000` and
`http://api.localhost:3000`. To support these, you can dedicate a port exclusively to a single session:

```toml
[ports]
web = { port = 3000, exclusive = true }
```

`hotdesk forward --exclusive 3000` does the same for a running session. It fails with an error if the session
already forwards that port in standard mode.

On an exclusive port, hotdesk passes every request straight through regardless of the `Host` header. Names
ending in `.localhost` work in browsers without extra setup; other hostnames must already resolve to the host
(hotdesk does not edit `/etc/hosts` or DNS).

No session gets a [hotdesk browser name](browser-names.md) on an exclusive port. Any other session requesting
the same port receives the next free port and gets its browser name there. When the owning session ends, the
port is released and is not reassigned to another running session.

If the port is already occupied at startup, hotdesk falls back to the next free port and reports it—meaning the
project's own hostnames on the original port will point elsewhere.

## Without this setting

Custom project hostnames also work without `exclusive`, but only for the session that owns the port. Once that
session exits, those hostnames stop working as long as other sessions still hold browser names on that port.
