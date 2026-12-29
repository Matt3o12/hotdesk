# Rosetta

With the Rosetta extension enabled, a VM on macOS can run `amd64` (Intel/AMD) Linux binaries using Apple's
Rosetta translation. This is primarily useful for [Docker containers](docker.md) that are only published for
`amd64`.

```toml
[rosetta]
enable = true   # default: false
require = true  # default; set to false to allow starting without Rosetta
```

Pass `--rosetta` (`hotdesk --rosetta claude`) to enable it for a single session.

Translated binaries execute transparently alongside native ones. They must supply their own `amd64` shared
libraries, because the VM image only ships native libraries. Container images and Nix packages handle this
automatically, whereas standalone downloaded binaries often do not.

## Requirements

Requires macOS 26 or newer on Apple silicon. If Rosetta is not yet installed, hotdesk explains how to install
it. x86_64 machines do not need it. Long-term availability depends on Apple's future support for Rosetta on
macOS.

## Limits

32-bit binaries are not supported, nor are debuggers inspecting translated processes or binaries running in a
chroot without `/proc`.

## Later

- Allow Nix inside the VM to build `amd64` packages via Rosetta
