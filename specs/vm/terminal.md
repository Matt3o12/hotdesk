# Terminal

A session behaves like a normal local command: colours, window resizing, Ctrl+C, piped I/O, and copy-paste all
work as expected.

When stdin or stdout is not a TTY, the program inside the VM does not receive a TTY either, so commands compose
cleanly in shell pipelines and scripts:

```sh
hotdesk shell -c 'git log --oneline' > log.txt
```

Suspending a program with Ctrl+Z resumes it immediately, because there is no outer job-control shell inside the
VM to return to.

## Pasting images and files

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

Because the host clipboard may contain passwords, a VM can never read it on demand. Only an explicit Ctrl+V
exposes the image or files currently on the clipboard. Plain text is never transferred via Ctrl+V, and pasted
text never triggers a file copy even if it looks like a path. Copied filenames are sanitized so they cannot
inject control sequences or shell metacharacters into the prompt.

Files can only be pasted from [mounted folders](mounts.md) such as the project, and files hidden from the VM
(for example, shadowed by a cache) are refused. This restriction applies to image files as well, though not to
screenshots or raw copied images that have no backing file. Because some terminals allow programs to write to
the host clipboard, this prevents an agent from placing an arbitrary host file path on the clipboard and waiting
for you to press Ctrl+V.

Directories, symlinks, very large files, and unreadable images are rejected, with the reason shown in the
prompt. An image file that cannot be converted is pasted as a regular file instead. Symlinks are rejected
because an agent could replace a project file with one. For any file outside mounted folders, the error message
is intentionally generic so an agent cannot probe whether a host path exists.

Keyboard input pauses while copying is in progress. If copying takes too long—for instance, because macOS prompts
for permission or a cloud-backed file must download first—hotdesk times out so you can try again. Pressing
Ctrl+C cancels the wait immediately without pasting and forwards Ctrl+C to the program.

## Later

- Pasting files from outside mounted folders after explicit user confirmation
- Pasting images and files on Linux hosts (which would also enable it inside nested VMs)
