# Extensions

An extension adds support for a tool or capability that needs more than a package in the dev shell. Projects
enable an extension with a single setting:

```toml
[docker]
enable = true
```

| Extension             | Purpose                                                        | Default   |
| --------------------- | -------------------------------------------------------------- | --------- |
| [Nix](nix.md)         | Persist Nix builds across sessions and configure binary caches | Always on |
| [Docker](docker.md)   | Build and run containers inside the VM                         | Off       |
| [KVM](kvm.md)         | Run nested VMs inside the VM                                   | Off       |
| [Rosetta](rosetta.md) | Run `amd64` (Intel/AMD) binaries inside a VM on macOS          | Off       |
| [Cargo](cargo.md)     | Persist downloads and builds of Rust projects                  | Off       |

Pass `--docker`, `--kvm`, or `--rosetta` to enable an extension for a single session regardless of the
configuration file. The extension's other settings still apply. There is no flag to disable an extension from
the command line.

Extensions are built into hotdesk; there is no public plugin interface.

## Toolchains

Some extensions, such as [Cargo](cargo.md), only provide good defaults for a toolchain. For most projects,
enabling one is all the configuration that is needed.

A toolchain extension does not install the toolchain, which comes from the project's
[dev shell](../dev-shells/overview.md). It mainly sets up [caches](../storage/caches/overview.md) with fixed
names. It can have a few settings for what is typical for the toolchain. Everything else is changed under
`[caches]`, where a project can replace or switch off each of these caches.

These extensions are never enabled automatically, and they have no command-line flag, because a project either
uses a toolchain or does not.

## If the host does not support it

KVM and Rosetta are not available on every machine. When an enabled extension is unsupported on the host,
hotdesk explains what is missing and refuses to start. Set `require = false` to warn and continue without the
extension instead, allowing one configuration to work across different machines.

## Later

- **More toolchains:** the same kind of defaults for Node, Python, Go and others
- **Node:** a shared package cache or local mirror
- **Browser:** a headless browser controllable by the agent
