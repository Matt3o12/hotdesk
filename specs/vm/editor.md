# Editor

When a program inside the VM launches an editor—such as Claude Code when you press Ctrl+G, or `git commit`—hotdesk
opens the file in your own editor on the host. You get your usual setup and plugins without having to install them
in the VM.

This works for any program that respects `EDITOR` or `VISUAL`, across all sessions: agent sessions,
[`hotdesk shell`](../cli/shell.md), and [`hotdesk exec`](../cli/exec.md). You can also open a file yourself, with
`vim test.c`, `vi test.c`, `nano test.c`, or `$EDITOR test.c`.

## Choosing the editor

By default, hotdesk uses `VISUAL` or `EDITOR` from the host environment. You can override this in your global
configuration:

```toml
[editor]
command = "code --wait"
```

The command must stay running until you close the file. It can contain options, and hotdesk runs it the way Git runs
its editor. If no editor is set on the host, the feature stays off.

`[editor]` is only allowed in the global configuration, including its profiles, but not in project files, because
the command runs on the host and an agent can edit project files.

In the VM, hotdesk sets `EDITOR`. If your dev shell or [`[env]`](../host-configuration/variables.md) sets `EDITOR` or
`VISUAL`, programs use that editor inside the VM instead, unless it is one of the
[commands that open yours](#commands-that-open-your-editor). [`hotdesk doctor`](../cli/doctor.md) points out such a
variable in `[env]`, in case you did not intend this.

### Commands that open your editor

Most people type `vim` out of habit and do not think of `$EDITOR`. In a session, `vi`, `vim`, and `nano` therefore open
your editor, too, whichever one that is. You can choose other names in the global configuration:

```toml
[editor]
replace = ["vi", "vim", "nano"]   # the default; [] turns it off
```

Like `$EDITOR test.c`, `vim test.c` asks first, and the file does not have to exist yet. Without a file, or with
anything else that [your editor cannot open](#the-editor-in-the-vm), the real program of that name starts in the VM.
If you type only `vim`, hotdesk prints a line that explains this, which you see once you have left the editor.

Your editor only gets a copy of that one file. If you want to look around in the whole project, run `/usr/bin/vim`. A
full path always starts the program in the VM, and so does `sudo vim`. If your dev shell brings an editor of its own,
its name starts that one, because you have chosen it for this project.

Commands that hotdesk itself adds to the VM, such as `claude` or `wl-paste`, are never replaced.

A name can contain letters, digits, `.`, `_`, `+`, and `-`, but no `/`. Only list editors: hotdesk does not check that,
and with `git` in the list, `git status` would ask you to open a file called `status`.

### Turning it off

```toml
[editor]
enable = false   # default: true
```

Then nothing of the feature runs. hotdesk does not set `EDITOR` in the VM, replaces no commands, accepts no requests
for an editor, and never starts one on the host. Programs in the VM choose their editor as on any other computer: they
use what your dev shell or `[env]` sets, or else their own default.

## When hotdesk asks

Before opening your editor, hotdesk shows a [dialog](../cli/dialogs.md#during-a-session) naming the file—unless
you just pressed the agent's editor shortcut. This protects against unexpected launches, such as an agent running
`git commit` without a message. As with all dialogs, hotdesk ignores keypresses until you stop typing, so
keystrokes meant for the agent cannot accidentally confirm the dialog or land in the editor.

If you decline—or do not answer within 30 seconds—hotdesk reports an editor failure to the program, so a command
like `git commit` aborts without creating a commit. You can also choose to decline all further requests in this
terminal, except after the agent's shortcut.

Each terminal handles one request at a time. While a dialog or an editor is open there, any further request fails
immediately instead of waiting for its turn.

### After pressing the agent's shortcut

Both Claude Code and Antigravity open an editor when you press Ctrl+G. Because you just asked for it, hotdesk
opens the editor immediately without a dialog if all of the following are true:

- The complete request, with the content of the file, arrives within 3 seconds and is the first one since you pressed
  Ctrl+G.
- You have not pressed another key in the meantime.
- The file has the extension that agent uses for prompts (`.md` for Claude Code, `.txt` for Antigravity).

Otherwise, hotdesk shows the normal dialog, for example when the system is busy and the request arrives later. Only
if everything fits except the file type, hotdesk shows a warning dialog that only lets you confirm after 5 seconds:

```
Claude unexpectedly opened a file after you pressed Ctrl+G:

/home/you/shop/build.sh

Please make sure that you really want to open it on your computer.
If you think this is a bug in hotdesk, please report it.
```

In `hotdesk shell`, Ctrl+G has no special meaning because no agent is running.

## What the editor opens

Your editor never opens the file itself; instead, it opens a copy in a folder no VM can access. This stops an agent
from using a symlink or placing an editor configuration next to the file. The editor also starts in an empty
working directory—never inside the project—because some editors load configuration from the directory they start
in. As a result, it only sees that single file, not the surrounding project.

If the editor opens without a dialog, the copy is named after the agent: `hotdesk-claude.md` or
`hotdesk-antigravity.txt`. You can use these names in your editor's configuration, for example to highlight the
prompts of Antigravity as Markdown. Any other file keeps its own name (with unusual characters replaced) so your
editor can detect its file type. Only `.git` loses its dot, because Git would take such a file for a reference to a
repository, whose configuration can contain commands. The copy is never executable. The editor always gets its full
path, which starts with `/`, so a file named like an option, such as `-u`, is still opened as a file.

When you save and close the file, your changes are sent back to the program. If you change nothing, the file in the VM
stays as it is, and a new file that you never save is not created. If the editor exits with an error
(for example, with `:cq` in Vim), the program sees that failure too and the file in the VM stays as it is.

If hotdesk cannot send your changes back, for example because the program in the VM has ended or cannot write to the
file, it keeps your version in `~/.local/state/hotdesk/editor/` and tells you where it is at the end of the session.
The same happens if you have saved changes and the editor then fails, for example because you close the window of the
terminal. It never deletes such a file. hotdesk never closes your editor either: a session that ends in the meantime
waits for you to close it.

### While the editor is open

There is no time limit for editing. The program that opened the editor waits for it, but everything else in the VM
keeps running: background processes, other terminals, network connections, and forwarded ports. Claude Code waits as a
whole, including its subagents, and continues when you close the editor. The terminal then also shows what the VM has
printed in the meantime.

Your editor takes over the terminal, and hotdesk handles no keys itself. In a terminal editor such as Vim, Ctrl+C
therefore works as usual. If your editor opens in its own window, the terminal shows that hotdesk is waiting for it.
Pressing Ctrl+C there stops the waiting command, such as `code --wait`, and reports an editor failure to the program.
The window may stay open, but anything you save in it no longer reaches the VM. What you have saved before is kept,
as described above.

## In `hotdesk exec`

Each terminal works on its own. If you run `git commit` in `hotdesk exec`, the dialog and the editor appear in that
terminal, and the agent in the other one is not interrupted. The editor is the same as in the rest of the session.

hotdesk always asks here, because it does not know which keys open an editor in the programs you run.

Programs in a VM are not isolated from each other, so an agent can also make a dialog appear in one of your other
terminals. It cannot answer that dialog.

## The editor in the VM

In some cases, hotdesk cannot open the file in your own editor. It then starts one in the VM instead, with the same
arguments. That is `vi`, or the program whose name you typed if the VM has it. `nano`, for example, is not installed, so
`vi` starts there, too. These are the cases:

- There is no file, as with `$EDITOR` alone.
- You or an agent use a name such as `vim`, and the input is no terminal, as in `vi test.c < commands`. Your editor
  would ignore these commands, and the change would be lost without an error.
- A program passes options or several files. `less`, for example, runs `$EDITOR +10 file` to open line 10.
- The file is larger than 100 MB, or it exists but is not a regular file, such as a folder or a device. A symlink to a
  regular file works, and saving changes the file it points to.
- The dialog does not fit into the window, for example because the path is very long.
- The session has no terminal, or one that [cannot show dialogs](../cli/dialogs.md#when-a-dialog-is-not-possible).
  [`hotdesk doctor`](../cli/doctor.md) tells you if yours is one of them.

Except for the line about a missing file, hotdesk does not say so by itself, because a message could disturb the
program that wanted the editor. To find out why a file did not open in your own editor, run the command again with the
log turned on:

```sh
HOTDESK_STDERR_LOG=debug git commit
```

It then prints each step and the reason, such as "no file was given". The reason is also in the
[log of the session](../cli/logging.md#hotdesks-programs-in-the-vm). The log names files, but never shows what is in them.

## Limits

- The editor runs unsandboxed on the host, and an agent controls the file's contents. A bug in your editor or a
  plugin could let crafted content cause harm on the host. File contents can also override the detected file type
  or change editor settings directly, as with Vim modelines or Emacs local variables.
- After you press Ctrl+G, an agent can still change the file's contents before your editor opens it.
- A file that configures an editor, such as `.editorconfig` or `.dir-locals.el`, keeps its name. While you edit it, your
  editor can apply it to the file itself. If it configures a tool, such as `eslint.config.js` or `Cargo.toml`, a plugin
  of your editor may run code from it, or code that it points to, on the host as soon as you open the file.
- Some terminals pass on control characters in pasted text. If the program does not ask for marks around pasted text
  either, a pasted BEL character counts as Ctrl+G.
- If a wildcard in `[env]`, such as `"*"`, forwards `VISUAL` from the host, that counts as set in `[env]`, too, so
  programs use that editor inside the VM, unless its name is in `replace`. `hotdesk doctor` does not notice this.
- If an agent changes the file while you edit it, your version replaces the agent's.
- If hotdesk itself is killed while the editor is open, the copy stays in `~/.local/state/hotdesk/editor/`.
- If the program in the VM ends while the dialog or the editor is open, they stay open.
- Some terminals only have one setting for how they send keys such as Ctrl+Shift+A. After the editor has closed, a
  program that has changed it may get these keys differently until it starts again.
