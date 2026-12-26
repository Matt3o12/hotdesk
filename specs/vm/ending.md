# Ending a session

A session ends when the agent or the shell exits. hotdesk then makes sure that all files of the project are on
the host, saves what [later sessions](../storage/overview.md) get again, and deletes the VM. This usually
takes no time that anybody notices.

If the host does not confirm in time that all files are stored, hotdesk says so.

## Leaving early

During a session, Ctrl-C belongs to the program in the VM. While hotdesk finishes the session, it works like
this:

1. The first Ctrl-C shows what hotdesk is doing and what is lost by quitting now, such as caches or Nix builds
   that are not saved yet.
2. The next one forces the exit, whatever hotdesk is doing.

A forced exit leaves no VM behind, does not damage what was saved before, and says what was lost. Holding the
key for a moment does not count as pressing it again. The exit status tells that there was a signal.

Other requests to stop hotdesk count like Ctrl-C. Closing the window ends the session but forces nothing.

## If a VM does not stop

Sometimes the operating system cannot end the process of a VM. hotdesk waits for a while, names the process
and goes on without it. Caches that are not saved by then are lost.

A later start removes what is left once the process is gone. If hotdesk cannot be sure about that,
`hotdesk doctor` names the folder that the user can delete.
