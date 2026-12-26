# Nix

Every VM contains Nix, so that agents can build and check projects with it. This extension is always on. It
keeps [what a session builds](../storage/nix.md) for later ones, and lets Nix use the binary caches of the
user.

## Binary caches

```toml
[nix.caches.work]
url = "https://cache.example.org/main"
public-keys = ["main:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="]
```

They are used in addition to the public cache of Nix, in sessions and while a
[dev shell](../dev-shells/preparing.md) is prepared. hotdesk does not take over the host's settings for Nix,
because they can contain logins and caches that only work there.

Nix ignores everything that is not signed with one of the public keys. Sessions never upload anything, because
a changed result would otherwise reach every computer that trusts the cache.

If a cache cannot be reached, Nix goes on without it. It may then spend a long time building what it could
have downloaded.

## Binary caches with a login

This is not built yet, and `login` is an error that says so. It is planned together with the
[network sandbox](../networking/sandbox.md).

```toml
[nix.caches.private]
url = "https://cache.example.org/private"
public-keys = ["private:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="]
login = { file = "~/.secrets/nix-cache" }
```

`login` names a file on the host with the secret. [No VM will see it](../networking/secrets.md), but the agent
and the flake of a dev shell can use the cache with it. The login should therefore only allow reading.
