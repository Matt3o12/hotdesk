# Files

`[files]` copies files of the host into the VM, for example the configuration of a tool that hotdesk does not
know.

```toml
[files]
ripgrep = "~/.config/ripgrep/config"
npm = { source = "~/.config/vm/npmrc", target = "~/.npmrc" }
```

A file appears at the same place as on the host, or at its `target`. It is copied when the session starts, and
changes in the VM are lost. A program can be copied too, and stays executable.

Large files are refused, because they would slow down every start. For those and for whole folders, use a
[mounted folder](../vm/mounts.md#other-folders).

A copy cannot replace a file that hotdesk creates, such as the agent's state. It also cannot be in a mounted
folder, a cache or a system folder of the VM. A `~/.gitconfig` is possible, see [Git](git.md).

## Links

Links to a file are followed, for example into the Nix store. A link that an agent can change is an error,
because the agent could then choose any file of the user for the next VM. This concerns links in every folder
that the session can write to, in other worktrees, and in the state of all
[profiles](../configuration/profiles.md), whichever one starts.

hotdesk does not notice if only an agent in another project can change the link. It also forgets the state of
a profile that was removed, and the usual folder of the agent once every profile that uses it is disabled.
Links that an agent has left there before are followed again.

A link that leads into the Nix store in the end is always possible, for example one of Home Manager in the
agent's state. An agent that changes it can only choose another file from the store, and those
[are open to it anyway](../agents/claude/settings.md#files-from-the-nix-store).

The file itself can be in a folder that an agent can write to. The agent then decides what the next VM gets,
but only from what it has written itself.
