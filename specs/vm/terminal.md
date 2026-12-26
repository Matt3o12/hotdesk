# Terminal

A session behaves like a program on the host. Colours, resizing, Ctrl-C and piped input work, and text can be
copied and pasted.

If input or output is not a terminal, the program in the VM does not get one either. The output of a command
can therefore be used in scripts:

```sh
hotdesk shell -c 'git log --oneline' > log.txt
```

A program that suspends itself with Ctrl-Z continues at once, because there is no shell to return to.

## Images from the clipboard

This is planned and not built. Text can be pasted into Claude, but images cannot.

The clipboard may contain passwords, so a VM must never be able to ask for it by itself. Only a key press of
the user on the host would make one image available to the VM, for a few seconds, and never text.
