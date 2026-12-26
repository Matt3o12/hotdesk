# Nix builds

Build outputs produced by Nix inside a session are persisted for other sessions of the same repository, so
`nix build` and `nix flake check` only rebuild what changed. This is built into the
[Nix extension](../extensions/nix.md) and requires no configuration.

Unlike caches, Nix builds are shared live across concurrent sessions: as soon as a build output is saved, other
sessions can reuse it without overwriting each other's work.

Only locally built outputs (and sources fetched during those builds) are persisted; everything else can be
re-fetched from its upstream cache. The VM's Nix store as a whole is discarded on exit so an agent cannot
tamper with tools or the agent binary used by later sessions.

Nix does not block waiting for uploads to finish. When a session exits, hotdesk waits up to a few minutes for
any remaining build outputs to finish saving.

If a saved build is missing or corrupted, Nix transparently rebuilds it. If the build cache cannot be used at
all, hotdesk warns and starts the session without it.

## Size

Each repository retains roughly 10 GB of Nix builds. At the end of a session, hotdesk evicts the least recently
used entries to stay within budget. Usage may temporarily exceed the limit during a session.

## Safety

The host treats saved Nix builds as untrusted: it never inspects their contents, never follows symlinks, and
removes unexpected files. One session cannot use the build cache to write to files belonging to another session.

A session can store a bad build result that another session in the same repository might reuse, though it
cannot override packages from a signed binary cache as long as that cache is reachable.

A hostile session can cause Nix in other concurrent sessions of the same repository to hang; hotdesk does not
prevent this.

## Limits

Nix only reuses complete derivation outputs. Changing an input file rebuilds every derivation that depends on
it, and flake evaluation still runs fresh in each session.
