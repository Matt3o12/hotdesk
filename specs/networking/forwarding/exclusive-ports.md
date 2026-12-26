# Exclusive ports

Some projects use names of their own, such as `http://shop.localhost:3000` and `http://api.localhost:3000`.
For them, a port can belong to a single session:

```toml
[ports]
web = { port = 3000, exclusive = true }
```

`hotdesk forward --exclusive 3000` does the same for a running session. It is an error if the session already
has this port in the usual way.

hotdesk then passes on every request, whatever name it uses. Names that end with `.localhost` need no setup in
browsers. Others have to lead to the host, which hotdesk does not set up.

No session has a [name](browser-names.md) of hotdesk at this port. Another one that wants the port gets the
next free one, and has its name there. When the session ends, the port is free again, and nobody takes it
over.

If the port is already taken at the start, hotdesk uses the next free one and says so. The project's own names
then lead to the wrong place.

## Without this setting

A project's own names also work without `exclusive`, but only for the session that got the port. Once it has
ended, they lead nowhere as long as other sessions have their names there.
