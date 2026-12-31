# Saving caches

Each session works on its own copy of a cache, so concurrent sessions run without waiting on locks or stepping
on each other. Creating the copy takes negligible time and space until files are modified.

When a session ends, its copy replaces the saved cache if anything changed. Copies are not merged—the last
session to exit wins. This keeps behaviour simple and avoids corrupted mixed states, though downloads from an
earlier-exiting concurrent session are overwritten.

All remaining processes in the VM (such as background servers) are stopped before saving begins. Saving is
nearly instant on macOS, and can take longer on [Linux](../../vm/platforms.md#linux) if the filesystem does not
support fast cloning.

Saves are atomic: a cache is saved completely or not at all. If a session crashes, the next session resumes
from the last completed save. If saving fails, hotdesk reports the error.

A session's copy is only kept if its file system is undamaged and it is still a plain disk. A VM can write to its disk
whatever it wants, also something that makes the disk look like another kind of disk image to the host. Such a copy is
not saved, and the previous one stays. The same holds for prepared dev shells and system updates.

The `type` setting controls this strategy. Currently, the only supported value is `copy` (the default).
