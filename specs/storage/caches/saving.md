# Saving caches

Every session works on its own copy of a cache. Sessions can therefore run at the same time without waiting
for each other. The copy takes no time and no space until something changes.

When a session ends, its copy replaces the saved one if anything has changed. Copies are not merged: the
session that ends last wins. This is simple and never mixes two states, but the other session's downloads are
lost.

Everything that still runs in the VM is stopped before a cache is saved, such as a server in the background.
Saving is quick on a Mac, and can take longer on [Linux](../../vm/platforms.md#linux).

A cache is saved completely or not at all. After a crash, the next session starts with what was saved before.
If hotdesk notices that a cache cannot be saved, it says so.

The setting `type` stands for this behaviour. So far, its only value is `copy`, which is also the default.
