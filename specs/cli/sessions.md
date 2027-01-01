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
  This can be higher than what the programs inside it currently need: on macOS, a VM holds on to all memory it has
  ever used. On Linux, it can [return](../vm/overview.md#giving-memory-back) most of it, though not all. It can
  also be slightly above the limit, because running the VM takes some memory of its own.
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

### In scripts

`hotdesk list --json` outputs the same information as a JSON array with one object per session:

```json
[
  {
    "name": "review",
    "project": "/home/me/dev/website",
    "runs": "claude",
    "started": "2026-12-30T09:15:00Z",
    "cpu_percent": 22.4,
    "memory_bytes": 1512345600,
    "memory_limit_bytes": 8589934592,
    "ports": [
      {
        "vm_port": 3000,
        "host_port": 3000,
        "host_address": "127.0.0.1",
        "url": "http://review.localhost:3000"
      }
    ]
  }
]
```

- Without running sessions, the array is empty.
- Project folders are full paths. Memory is in bytes, the start is a point in time in UTC, and CPU is a number where 100
  equals one core.
- Each port is an object with the port in the VM, the port and address on the host, and the URL. The address is
  `127.0.0.1` if only your computer can reach the port. A session without ports has an empty array.
- A value that hotdesk cannot find out is `null`. Errors go to standard error, so the output is always valid JSON.

The names and meanings of these fields stay the same. Later versions can add fields, so scripts should ignore those they
do not know.

### What is not shown

`hotdesk list` never displays the arguments passed to an agent or shell, because they may contain prompts or
secrets. If one session cannot be inspected, `list` reports the error and still shows the rest. Leftover state
from crashed sessions is detected by [`hotdesk doctor`](doctor.md).

A VM that only [prepares a dev shell](../dev-shells/preparing.md) or [installs updates](../updates.md) is not a session,
so it is not listed, although it can use a lot of CPU for minutes.

## Names

Every session gets a name, used in commands such as `hotdesk forward` and in browser URLs. By default, the name is
derived from the project folder. If other sessions with that name are running, a numeric suffix is added (for
example, `fix-login-2`). It is always one higher than the highest one still running, so the names stay in the order
in which the sessions started. Use `--name` to pick a custom name:

```sh
hotdesk --name review claude
```

Choosing a name that is already in use by a running session fails with an error. Names consist of lowercase
letters, digits, and hyphens so they are valid hostnames. A session keeps its name until it ends.
