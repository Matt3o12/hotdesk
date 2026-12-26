# VM

Every session gets a new Linux VM of its own, which is deleted when the session ends. An agent can therefore
change its system without consequences for the host or for other sessions.

There is no service in the background. Starting is fast, and VMs only need space for what they change. An
update of hotdesk does not affect VMs that are running.

If a VM crashes, restarts or can no longer be reached, its session ends and the user sees what the VM has
reported. The next start removes whatever a crash has left behind.

## Size

```toml
memory = "8G"
cpus = 6
```

VMs are small by default. A project that needs more says so in the
[configuration](../configuration/overview.md), and `--memory` and `--cpus` change the size for one session. A
VM cannot be larger than the computer.

Memory is a limit and not a reservation. Several busy VMs together can therefore use more than the computer
has.

## Inside the VM

The [system](image.md) is a small Debian. The agent is a normal user who can become root, the administrator of
the VM, at any time without a password. The VM is the boundary, not the user in it.

The project and other [mounted folders](mounts.md) are on the host, and changes there are real. Everything
else is lost at the end, except for what hotdesk [stores](../storage/overview.md) for later sessions.

Only the user who has started hotdesk can enter the VM from outside. This does not use a network, so there is
no password or key to manage. The only other way in are
[forwarded ports](../networking/forwarding/overview.md).

## Later

- A warning if the running VMs could together use more memory than the computer has
