# Rosetta

With this extension, a VM on a Mac also runs programs for Intel and AMD processors (`amd64`), which Apple's
Rosetta translates. This is most useful for [containers](docker.md) that only exist for these processors.

```toml
[rosetta]
enable = true   # default: false
require = true  # default. With false, a session without Rosetta is possible
```

`hotdesk --rosetta claude` switches it on for one session.

Such programs start like all others. They have to bring their own libraries, because the VM has none for these
processors. Containers and programs from Nix do that, and a single downloaded program often does not.

## Requirements

This needs a Mac with macOS 26 or newer. If Rosetta is not installed yet, hotdesk says how to do that. How
long it will work is open, because Apple reduces what Rosetta can do in future versions of macOS.

## Limits

Programs for 32 bits do not work. Neither do debuggers that look into a translated program, and programs in a
root folder without `/proc`.

## Later

- Let Nix in the VM build for Intel and AMD processors
