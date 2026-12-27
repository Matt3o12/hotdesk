# Installing Antigravity

Antigravity is [installed like every agent](../installing.md): hotdesk downloads the latest version and keeps it
up to date, or a profile points to a Nix package. Two things differ from Claude Code because Google provides
neither release signatures nor versioned channels.

## No signature

Google does not sign the Linux release. It only publishes a checksum from the same service that announces the
latest version. hotdesk verifies the download against this checksum and accepts both only over HTTPS from
Google's servers.

This catches a corrupted download, not a forged one. An attacker who compromises that service could make hotdesk
install an arbitrary binary. It would only ever run inside VMs, never on the host, but it would still have
access to the project and the agent's login.

If you do not want to rely on unsigned downloads, set `package` to a Nix package instead. hotdesk will then use
that package directly and download nothing.

## Only the latest version

Google only publishes the latest version and offers no release channels. `version` therefore only accepts
`latest`; passing `stable` or a specific version number fails with an error explaining this. To roll back after
a broken update, pin an older version with a Nix package.

Antigravity's built-in updater is disabled inside the VM, because the next session would not keep the update.

If you install Antigravity with Home Manager, sessions can [use the same
version](../../configuration/home-manager.md#antigravity).

## Later

- Verifying a signature once Google publishes one
- Rolling back to the previously installed version
