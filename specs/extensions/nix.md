# Nix

Every VM includes Nix so agents can build and check Nix-based projects. This extension is always on: it
persists [Nix build outputs](../storage/nix.md) across sessions and lets Nix use your configured binary caches.

## Binary caches

```toml
[nix.caches.team]
url = "https://cache.example.org/main"
public-keys = ["main:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="]
```

Configured caches are used alongside the public Nix cache, both in sessions and while preparing a
[dev shell](../dev-shells/preparing.md). hotdesk does not copy the host's Nix configuration, because it may
contain credentials or host-only caches.

Nix rejects any artifact not signed by one of the listed public keys. Sessions never upload to binary caches,
preventing a compromised or buggy agent from poisoning a cache trusted by other machines.

If a cache is unreachable, Nix continues without it—which may result in lengthy local builds instead of
downloads.

## Binary caches with a login

This feature is not implemented yet; setting `login` currently fails with an error saying so. It is planned
alongside the [network sandbox](../networking/sandbox.md).

```toml
[nix.caches.private]
url = "https://cache.example.org/private"
public-keys = ["private:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="]
login = { file = "~/.secrets/nix-cache" }
```

`login` points to a host file holding the credential. [No VM will see the secret](../networking/secrets.md),
but both the agent and dev shell preparation can authenticate against the cache. Use a read-only credential.
