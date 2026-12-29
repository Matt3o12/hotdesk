# Files

`[files]` copies individual host files into the VM—for example, configuration for a tool hotdesk does not
handle directly.

```toml
[files]
ripgrep = "~/.config/ripgrep/config"
npm = { source = "~/.config/vm/npmrc", target = "~/.npmrc" }
```

Each file is placed at the same path as on the host, or at `target` if specified. Files are copied at session
start, so edits made inside the VM are discarded when the session ends. Executable files keep their executable
bit.

Large files are rejected to avoid slowing down every startup. Use a
[mounted folder](../vm/mounts.md#other-folders) for large files or entire directories.

A copied file cannot overwrite files managed by hotdesk (such as agent state), nor can it target a mounted
folder, a cache, or a VM system directory. Targeting `~/.gitconfig` is allowed; see [Git](git.md).

## Links

Symlinks to files are followed (for example, into the Nix store). A symlink that an agent can modify is an
error, because the agent could otherwise point the next VM at arbitrary host files. This applies to symlinks in
any folder writable by the session, in other worktrees, and in the state folder of every
[profile](../configuration/profiles.md), regardless of which profile is started.

hotdesk cannot detect if only an agent in another project can modify the symlink. It also stops tracking the
state folder of a removed profile, and the agent's default state folder once every profile using it is disabled;
any symlinks an agent left behind there will be followed again.

A symlink that ultimately resolves into the Nix store is always allowed (for example, one managed by Home Manager
inside an agent's state folder). Even if an agent modifies it, it can only point to another file in the Nix
store, which is [already accessible to it](../agents/claude/settings.md#files-from-the-nix-store).

The target file itself may reside in a writable folder; in that case, the agent can control the file's contents
for the next VM, but cannot exfiltrate other host files.

Files from hotdesk's own folders are an error, because they contain [states](../agents/state.md) of other sessions.
