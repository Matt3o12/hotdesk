# Dialogs

Sometimes hotdesk needs a decision from you, such as whether to start a profile in a project. Every prompt
follows the same rules, so you know what you are agreeing to and never agree by accident.

hotdesk asks as rarely as possible. Anything you can decide in advance belongs in the
[configuration](../configuration/overview.md) instead.

## Rules

- A prompt states what will happen if you agree and names the exact target (such as the file or profile).
- Ignoring a prompt or pressing Enter without an answer always declines.
- Names and paths may have been chosen by an agent. Characters that could hide or rearrange text are made visible.
- hotdesk never asks for a password or any other secret.
- If hotdesk cannot ask (for example, in a script), it treats the answer as no, explains why, and says what to do
  instead where possible.

## Outside a session

Before a session starts, and in commands such as `hotdesk forward`, a question is a normal line in the terminal.
You type the answer and press Enter:

```
hotdesk: ~/code/shop belongs to the project group 'work'. Start claude-second anyway? [y/N]
```

When there are multiple choices, each is numbered.

## During a session

While a session is running, the program in the VM uses the whole terminal. hotdesk temporarily clears the screen
and shows a centred box:

```
╭─ hotdesk ────────────────────────────────────╮
│                                              │
│  Paste this file into the VM?                │
│                                              │
│  /Users/you/Documents/report.pdf             │
│  1.2MB                                       │
│                                              │
│  The agent will be able to read it.          │
│                                              │
│  y  paste          any other key  cancel     │
│                                              │
╰──────────────────────────────────────────────╯
```

This is how hotdesk asks before [pasting](../vm/pasting.md#which-files-can-be-pasted) a file the VM cannot
read, or opening a file from the VM in [your editor](../vm/editor.md#when-hotdesk-asks). In a terminal without
UTF-8, the box consists of plain characters.

The dialog is always visible, whether the program scrolls normally (like a shell) or uses the full screen (like
Vim), and restores the screen when it closes.

### Answering

You answer with a single keypress, without pressing Enter. Only the keys listed in the dialog confirm; any other
key cancels. This includes Ctrl+C, which only closes the dialog and does not reach the VM.

The key hints appear after a short delay, once you stop typing. Until then, keypresses are ignored so a key you
were already about to press cannot accidentally answer the dialog. Once the options appear, your next keypress
counts. You can set the delay to anything from 0.2 to 10 seconds:

```toml
[dialogs]
delay = 1.5  # in seconds
```

Only keys you actually type count. Terminals also send replies to programs in the same way as typed text, and a
program in the VM can influence what they contain. hotdesk ignores those replies, as well as pasted text.

If you do not answer within a minute (or 30 seconds for editor requests), the dialog closes automatically and
cancels the request. hotdesk then tells you that nothing was done, in case you were away.

### When a dialog is not possible

Long names and paths wrap across lines and are never truncated. If the terminal window is too small to fit the
entire dialog, confirmation is disabled. For a file that a program wants you to edit, hotdesk then shows no dialog at
all, and the program uses the [editor in the VM](../vm/editor.md#the-editor-in-the-vm).

Some terminals do not tell hotdesk enough to restore the screen afterwards. In those terminals, hotdesk declines
without asking and explains why, and programs use the [editor in the VM](../vm/editor.md#the-editor-in-the-vm).
[`hotdesk doctor`](doctor.md) tells you in advance whether your terminal is one of them.

The same happens if the terminal does not show the text of the dialog. Some terminals have modes in which text goes to a
printer or into a file instead, and a program in the VM can turn them on. hotdesk therefore checks that the text really
appears, and until then, no key counts.

If a terminal takes a long time to say which screen it shows, you can press Ctrl+C to stop waiting. Nothing is
pasted then, and the key does not reach the VM.

### Limits

- While a dialog is open, the terminal shows no new output. A program that prints a lot waits until the dialog closes.
  Everything else in the VM goes on.
- A program in the VM can make hotdesk decline without asking, with a mode in which the terminal shows no text.
- A program in the VM can draw something that looks like a dialog. Answering it has no effect on the host.
- A program in the VM can influence what a dialog is about—for example, by placing a file on the clipboard—and
  it can open an editor dialog on its own. Only confirm actions you just initiated yourself.
- Letters that look alike, such as the Latin and the Cyrillic "a", are shown as they are. Two different names can
  therefore look the same.
- Scrolling with the mouse wheel cancels the dialog in terminals that always turn it into arrow keys.
- If the program uses the full screen, its images disappear until it draws them again.
- In tmux with `allow-passthrough`, a program in the VM can place an image over the dialog that hotdesk cannot
  delete.
- If a program prints a lot right as a dialog opens, a few stray characters may remain on the screen.

## Later

- Other prompts triggered by a program in the VM rather than by you, such as approving a host that the
  [network sandbox](../networking/sandbox.md) has blocked. An agent must not be able to interrupt you while you
  type, or keep asking until you give in. An approval that outlasts the session also needs special care, because
  it expands what later VMs are allowed to do.
