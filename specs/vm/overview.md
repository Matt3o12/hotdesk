# VM

Every session runs in a fresh, disposable Linux VM that is deleted on exit. Agents can install packages or
modify system files freely without affecting the host or other sessions.

There is no background daemon. VMs start quickly and only consume disk space for data they write. Upgrading
hotdesk does not disrupt already-running VMs.

If a VM crashes, reboots, or becomes unreachable, its session ends and hotdesk prints any diagnostic output
reported by the VM. The next startup cleans up anything left behind by a crash.

## Start

Before a VM starts, hotdesk prepares what it needs, such as a [dev shell](../dev-shells/preparing.md) or a new version
of the agent. This takes as long as it needs, and long steps show their progress. The VM itself then starts in a
moment, even on a busy computer: if it does not, something is wrong, and hotdesk gives up and prints what the VM has
reported.

## Size

```toml
memory = "8G"
cpus = 6
```

VMs default to a small size. Projects that need more resources can raise them in the
[configuration](../configuration/overview.md), and `--memory` and `--cpus` override them for a single session.
A VM cannot be configured with more resources than the host has.

If the memory is not enough, for example for a large build, Linux ends a program in the VM. Often, the only sign is the word
`Killed` or the exit status 137. Raise `memory` then.

Memory is a cap, not an upfront reservation, so multiple busy VMs can together demand more memory than the host
has available.

## Inside the VM

The [guest OS](image.md) is a minimal Debian system. The agent runs as a regular user with passwordless `sudo`:
the VM itself is the isolation boundary, not user permissions inside it.

The project and any other [mounted folders](mounts.md) live on the host, so edits there take effect
immediately. Everything else is discarded on exit unless hotdesk [persists it](../storage/overview.md) for
future sessions.

Only the host user who started hotdesk can attach to the VM from outside. Communication does not use a network,
so there are no passwords or SSH keys to manage. [Forwarded ports](../networking/forwarding/overview.md) are the
only other way into a VM.

## Later

- Warn when running VMs have combined memory limits exceeding the host's physical RAM
