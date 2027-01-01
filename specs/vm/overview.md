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

Most projects need neither setting. By default, a VM gets:

- **Memory:** 4 GB, capped at half the host's memory.
- **CPUs:** all of the host's CPUs except two, which stay free for the host. To keep builds from running out of
  memory, this is capped at one CPU per 512 MB of memory (up to 8 for a 4 GB VM), with a minimum of two if the
  host has them.

If you set only `memory`, the CPU count scales with it: more memory also allows more CPUs. Setting `cpus` uses
that exact number. Multiple VMs can share the host's CPUs, so giving each VM plenty of them does no harm. Memory
cannot be shared the same way, which is why its default is more conservative.

Projects that need more resources can raise either setting in the
[configuration](../configuration/overview.md), and `--memory` and `--cpus` override them for a single session. A
VM cannot be configured with more resources than the host has.

If a VM runs out of memory, such as during a large build, Linux terminates a process inside it. Often the only
sign is `Killed` or exit status 137. Raising `memory` usually fixes this. When each build step uses a lot of
memory—as in large C++ or Rust projects—lowering `cpus` also helps by running fewer steps in parallel.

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
