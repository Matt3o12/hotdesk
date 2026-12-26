# Extensions

An extension adds support for a tool that needs more than a program in the VM. A project switches it on with
one setting:

```toml
[docker]
enable = true
```

| Extension             | What it is for                                             | Default   |
| --------------------- | ---------------------------------------------------------- | --------- |
| [Nix](nix.md)         | Keep what Nix builds, and use the user's binary caches     | Always on |
| [Docker](docker.md)   | Run and build containers in the VM                         | Off       |
| [KVM](kvm.md)         | Run VMs in the VM                                          | Off       |
| [Rosetta](rosetta.md) | Run programs for Intel and AMD processors in a VM on a Mac | Off       |

`--docker`, `--kvm` and `--rosetta` switch on an extension for a single session, whatever the configuration
says. Its other settings still count. There is no option that switches one off.

Extensions are a part of hotdesk. There is no public interface for plugins.

## If the computer does not support it

KVM and Rosetta do not work on every computer. If one is switched on but not possible, hotdesk says what is
missing and does not start. With `require = false`, it only warns and starts without the extension, so that
one configuration suits different computers.

## Later

These are only ideas.

- **Cargo:** a section `[cargo]` with the usual [caches](../storage/caches/overview.md), so that nobody has to
  know the folders
- **Rust:** a compiler cache for several VMs at once, with a service on the host
- **Node:** a cache or a mirror for packages
- **Browser:** a headless browser that the agent can control
