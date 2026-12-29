# Ending a session

A session ends when the agent or shell exits. hotdesk flushes project files to the host, saves
[persistent data](../storage/overview.md) for future sessions, and deletes the VM. Usually this finishes too
quickly to notice.

On a busy computer, this can take longer. hotdesk then says so and waits, but the VM does not get time without
end: after several minutes, hotdesk gives up on what the VM has not stored yet and reports it. No part can use
up the time of the others. If storing the project files fails or hangs, hotdesk still saves the persistent data,
as long as the VM runs.

What hotdesk itself does with the finished data has no time limit, because giving up would lose it. Pressing
Ctrl+C twice ends the wait at any time, as described below.

## Leaving early

While a session is running, Ctrl+C goes to the program inside the VM. Once shutdown begins, Ctrl+C works in two
stages:

1. The first Ctrl+C reports what hotdesk is currently doing and what would be lost by aborting (such as unsaved
   caches or Nix builds).
2. A second Ctrl+C forces an immediate exit.

A forced exit still cleans up the VM, leaves previously saved state intact, and reports what was lost. Holding
Ctrl+C down briefly does not count as pressing it twice. The exit status reflects that hotdesk was interrupted.

Other termination signals behave like Ctrl+C. Closing the terminal window ends the session cleanly without
forcing an abort.

## If a VM does not stop

Occasionally the host OS cannot terminate a VM process promptly. hotdesk waits briefly, prints the process
details, and exits without it; any caches not yet saved are lost.

On macOS, the system can also keep using a VM's disk after the VM has ended. hotdesk then waits a little longer.
If the disk is still in use after that, hotdesk neither copies nor deletes it, so any caches on it that are not yet
saved are lost as well.

A later startup cleans up leftover files once the process is gone and the disk is free. If hotdesk cannot verify
whether cleanup is safe, `hotdesk doctor` prints the folder path so you can delete it manually.
