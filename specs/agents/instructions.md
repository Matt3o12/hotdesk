# Global instructions

Global instructions are the instructions you give an agent across all projects, such as `~/.claude/CLAUDE.md`.
By default, they also apply inside the VM.

If your host instructions are mostly about your own machine—its tools, paths, or local setup—they may not be
useful inside a VM. A [profile](../configuration/profiles.md) can replace them with a different file:

```toml
[profiles.claude]
global-instructions = "~/.config/hotdesk/vm-instructions.md"
```

| `global-instructions` | What the agent reads in the VM |
| --------------------- | ------------------------------ |
| not set               | Your host global instructions  |
| `"~/file.md"`         | That file instead              |
| `false`               | None of your instructions      |

The setting works the same way for every agent, replacing these files in the agent's default folder:

- **Claude Code:** `CLAUDE.md`
- **Antigravity:** `AGENTS.md` and `GEMINI.md`, including those in `config`

Project-level instructions and hotdesk's own VM instructions are unaffected. Profiles inherit
`global-instructions`. If the configured file does not exist, hotdesk reports an error.

## Can the agent edit them?

Whether the agent's edits persist depends on `global-instructions` and the agent's [state](state.md):

- **Custom file:** Each session gets a fresh copy. The agent can edit the copy, while your host file stays
  untouched. Symlinks follow the same rules as [copied files](../host-configuration/files.md#links).
- **Unset, with a host-shared folder:** The agent works directly on your host file, so its edits persist and
  apply on the host too. The only exception is a symlink into the Nix store, which is copied into the VM
  instead.
- **VM-only state:** Each session gets a fresh copy of your instructions. The agent also has a separate
  persistent file in its state for its own notes; that file always applies, even when `global-instructions` is
  `false`.

When you set `global-instructions` alongside a host-shared state folder, your host `CLAUDE.md` still lives in
that folder. hotdesk masks it as empty inside the VM so the agent does not read it, and any edits to it are
discarded when the session ends.

## Limits

- hotdesk can only mask a `CLAUDE.md` that already exists. If none exists and the agent creates one in a
  host-shared folder, it persists and applies on the host. hotdesk informs the agent about this.
- hotdesk refuses to start a session if masking `CLAUDE.md` would also make it appear empty inside the
  project—for example, when the state folder is inside the project—because the agent could otherwise commit
  the empty file. A `CLAUDE.md` that is merely a symlink pointing into the project is allowed.
- Other files referenced from your instructions are not copied automatically. Add them to
  [`[files]`](../host-configuration/files.md) if the agent needs them.
- Antigravity only reads the first 12,000 characters of a file. hotdesk warns you if the instructions it
  copies exceed that length in total.
