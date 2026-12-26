# Pasting images and files

Pressing Ctrl+V passes an image or file copied on the host into the VM. Standard terminal paste shortcuts (such
as Cmd+V) only handle text.

A screenshot, copied image, or single copied image file becomes readable inside the VM for a few seconds, or
until Ctrl+V is pressed again. Agents attach it just as they would on the host, and unsupported image formats
are converted automatically.

Any other file (or multiple files at once) is copied into the VM, and the path to each copy is inserted into the
prompt. Copies are discarded when the VM exits, and editing them does not affect the host originals. This
relies on bracketed paste support in the foreground program (as in Claude and Bash); programs without it may
display extra escape characters.

While a file is on the clipboard, Ctrl+V is intercepted for pasting and loses any other binding (such as visual
block mode in Vim). When the clipboard holds an image, Ctrl+V is forwarded to the program as well. When it
holds plain text or is empty, only the keystroke is sent.

## Which files can be pasted

Files in [mounted folders](mounts.md), such as the project, are pasted immediately, because the VM can read them
anyway. Any other file is refused for now, including files in a mounted folder that are hidden from the VM, for
example by a cache.

**Planned, not yet implemented:** instead of refusing such a file, hotdesk asks first in a
[dialog](../cli/dialogs.md#during-a-session).

You can list folders that do not require confirmation:

```toml
[paste]
allow = ["~/Downloads", "~/Desktop"]
```

The VM still cannot see these folders, only the files you paste. `allow = ["/"]` allows all files without asking.

The dialog exists because some terminals let a program in the VM write to the host clipboard. An agent could put a
private key's path on the clipboard and wait for you to press Ctrl+V. Files in allowed folders do not have this
protection. Allowed folders whose path passes through a symlink an agent can modify are not accepted.

Screenshots and copied images are not files, so they never need a dialog. If your terminal cannot show
dialogs, only files in mounted and allowed folders can be pasted.

## What is never pasted

Because the host clipboard may contain passwords, a VM can never read it on demand. Only an explicit Ctrl+V
exposes the image or files currently on the clipboard. Plain text is never transferred via Ctrl+V, and pasted
text never triggers a file copy even if it looks like a path. Copied filenames are sanitized so they cannot
inject control sequences or shell metacharacters into the prompt.

Directories, symlinks, very large files, and unreadable images are rejected, with the reason shown in the
prompt. An image file that cannot be converted is pasted as a regular file instead. Symlinks are rejected
because an agent could replace a project file with one. For a file outside mounted and allowed folders, the
message never says whether it exists, so an agent cannot probe host paths.

## Waiting

Keyboard input pauses while copying is in progress. If copying takes too long—for instance, because macOS prompts
for permission or a cloud-backed file must download first—hotdesk times out so you can try again. Pressing
Ctrl+C cancels the wait immediately without pasting and forwards Ctrl+C to the program.

## Later

- Pasting images and files on Linux hosts (which would also enable it inside nested VMs)
