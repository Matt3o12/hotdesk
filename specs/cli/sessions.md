# Running sessions

`hotdesk list` displays all active sessions along with their resource usage:

```
$ hotdesk list
NAME       PROJECT        RUNS     CPU         MEMORY  UPTIME      PORTS  BROWSER
review     ~/dev/website  claude   22%    1.4GB / 8GB  2 hours     3000   http://review.localhost:3000
                                                                   5432   http://review.localhost:5432
fix-login  ~/dev/shop     claude  310%  11.2GB / 16GB  40 minutes  -      -
hotdesk: 2 sessions use 332% CPU and 12.6GB of memory
```

- **CPU** is the VM's current CPU usage, where 100% equals one full host core.
- **MEMORY** is the host memory currently held by the VM alongside its [configured limit](../vm/overview.md#size).
  Because a VM does not release memory back to the host once used, this can be higher than what the programs
  inside it currently need. It can also be slightly above the limit, because running the VM takes some memory as well.
  Sizes use the same unit as the setting, so `memory = "8G"` appears as `8GB`. A GB of memory has 1024 MB, while
  [`hotdesk storage`](../storage/cleanup.md#the-list) counts in steps of 1000, like the Finder.
- **PORTS** lists the [forwarded ports](../networking/forwarding/overview.md), each paired with a
  [browser URL](../networking/forwarding/overview.md#in-the-browser). Because hotdesk does not know what runs on a
  port, it prints a URL even for non-HTTP services such as a database. Ports
  [open to your network](../networking/forwarding/overview.md#reaching-a-port-from-other-devices) include their
  bind address, such as `0.0.0.0:3000:3000`. Each port has its own line.

The last line adds up the sessions and only appears if there are several. A `?` stands for something that hotdesk
cannot find out: a session does not respond, is just starting or ending, or was started by an older hotdesk that did
not record the limit. If a value of one session is unknown, the total shows a `?` for it as well.

hotdesk measures CPU and memory directly on the host rather than asking the VM, so an agent cannot falsify the
numbers. Helper processes that hotdesk runs alongside the VM, such as for networking, are not included. On Linux,
neither is memory that the host has moved to its swap space.

### What is not shown

`hotdesk list` never displays the arguments passed to an agent or shell, because they may contain prompts or
secrets. If one session cannot be inspected, `list` reports the error and still shows the rest. Leftover state
from crashed sessions is detected by [`hotdesk doctor`](doctor.md).

A VM that only [prepares a dev shell](../dev-shells/preparing.md) or [installs updates](../updates.md) is not a session,
so it is not listed, although it can use a lot of CPU for minutes.

## Names

Every session gets a name, used in commands such as `hotdesk forward` and in browser URLs. By default, the name is
derived from the project folder. If another running session already has that name, a numeric suffix is added
(for example, `fix-login-2`). Use `--name` to pick a custom name:

```sh
hotdesk --name review claude
```

Choosing a name that is already in use by a running session fails with an error. Names consist of lowercase
letters, digits, and hyphens so they are valid hostnames. A session keeps its name until it ends.
