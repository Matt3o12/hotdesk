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

You can [paste](pasting.md) images and files with Ctrl+V, and programs inside the VM can open files in
[your editor on the host](editor.md).
