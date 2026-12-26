# Nix builds

What Nix builds in a session is kept for the other sessions of the same repository. `nix build` or
`nix flake check` then only builds what is new. This is a part of the [Nix extension](../extensions/nix.md),
and there is nothing to configure.

All sessions use the same builds at the same time. A result is available to the others as soon as it is saved,
and no session replaces the work of another.

Only what Nix has built itself is kept, including the sources that it has fetched for a build. It can download
everything else again from where it came from. The Nix store as a whole ends with the VM, because later
sessions would otherwise run the agent and their tools from a store that an earlier agent could change.

Nix does not wait until a result is saved. At the end of a session, hotdesk waits a few minutes at most for
the rest.

If a saved build is missing or damaged, Nix builds it again. If none can be used, hotdesk says so and starts
without them.

## Size

About 10 GB are kept for each repository. At the end of a session, hotdesk deletes the builds that were not
used for the longest time. During a session, they can take more.

## Safety

The host does not trust the builds. It never looks into the files, follows no links, and deletes what does not
belong there. A session cannot use them to write to files that only another session may change.

A session can store a wrong result, and others of the same repository may use it. It cannot replace a package
from a signed binary cache, as long as Nix can reach that cache.

A hostile session can also make Nix hang in the other sessions of the repository while it runs. hotdesk does
not prevent that.

## Limits

Nix only reuses complete build steps. If a file changes, every step that uses it is built again. Nix also
evaluates a flake again in each session.
