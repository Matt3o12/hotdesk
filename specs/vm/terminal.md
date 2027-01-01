# Terminal

A session behaves like a normal local command: colours, window resizing, Ctrl+C, piped I/O, and copy-paste all
work as expected.

When stdin or stdout is not a TTY, the program inside the VM does not receive a TTY either, so commands compose
cleanly in shell pipelines and scripts:

```sh
hotdesk shell -c 'git log --oneline' > log.txt
```

Ctrl+Z brings you back to the shell on your computer, and `fg` continues the session. Programs in the VM keep running
meanwhile, but without network, forwarded ports, or new `hotdesk exec` sessions, because hotdesk itself is suspended.

If a session is killed, hotdesk puts the terminal back in order, so that your shell is usable again. It leaves the screen of
a program that uses the whole window, and turns off what programs have turned on: reports, such as those about the
mouse, and modes in which the text of your shell would be invisible or garbled.

You can [paste](pasting.md) images and files with Ctrl+V, and programs inside the VM can open files in
[your editor on the host](editor.md).

## Limits

- If a program has changed the colours of the terminal and is then killed, they stay changed. hotdesk cannot tell them from
  colours that your shell has set.
- If a program has switched a terminal such as xterm away from UTF-8 and is then killed, it stays that way. hotdesk does not
  switch it back, because your terminal may have been like this before.
- If a program has made the terminal send all text to a printer, and is then killed, the text of your shell goes there,
  too. hotdesk cannot end this without printing something. A new window helps.
