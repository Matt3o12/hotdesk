# The crates of hotdesk

A map for finding your way: which crate is responsible for what, what the program and the VM's image rely on from each
other, and which files on the host decide what the next VM may do. What hotdesk does and why is in the
[specs](../specs/overview.md). How a crate works is at the top of its `src/lib.rs` or `src/main.rs`.

## The idea

Most crates know one thing and nothing of the others. Two of them hold everything together:

- **`hotdesk-rules`**. Whatever knows a tool, such as an agent, an extension or Git, says what the VM should get as a list
  of simple rules: mount this folder, write that file, set this variable, keep that cache. `Plan` combines the rules of
  all of them, and refuses what does not fit together. Nothing after that knows where a rule came from.
- **`hotdesk-session`** starts a VM with a plan, connects the terminal, and stores and deletes everything at the end. It
  knows no agent, no extension and no configuration.

The command `hotdesk` is the place where everything meets. It reads the settings, asks the other crates for their rules,
and hands the plan to the session. Knowledge about one topic belongs in the crate for it, and not into the command.

## The layers

Each group only uses crates of its own and of the groups above it. The crates for one agent or one
platform, and the modules for one extension, do not use those for another one, so that more can be added next to them.

### Base

| Crate                | Responsible for                                                                           |
| -------------------- | ----------------------------------------------------------------------------------------- |
| `hotdesk-notice`     | Messages for the user, and making text from outside safe to print                         |
| `hotdesk-places`     | Where hotdesk's own folders are on the host                                               |
| `hotdesk-stored`     | How everything is named, locked and written that is stored for a project, and who owns it |
| `hotdesk-prepared`   | Disks that were prepared for a project: their versions, their use, and their deletion     |
| `hotdesk-remove`     | Deleting what a VM has filled, even while it still changes it                             |
| `hotdesk-rules`      | What a VM receives from the host, as rules, the plan that combines them, and quoting      |
| `hotdesk-ssh`        | The ssh commands that run programs in the VM                                              |
| `hotdesk-safe-name`  | Harmless names for copies of files                                                        |
| `hotdesk-repository` | What belongs to a Git repository, read without trusting its files                         |
| `hotdesk-wake`       | Reading from Unix sockets so that another thread can end it, also on macOS                |

### Logs

| Crate                | Responsible for                                              |
| -------------------- | ------------------------------------------------------------ |
| `hotdesk-events`     | Events of a program as lines of text                         |
| `hotdesk-log`        | Writing hotdesk's own log                                    |
| `hotdesk-log-files`  | The files of that log: names, sessions, deletion             |
| `hotdesk-log-view`   | Reading this log and those of VMs in the order of time       |
| `hotdesk-vm-log`     | The log of hotdesk's own programs in the VM                  |
| `hotdesk-background` | Starting programs that go on after a session, with their log |

### Disks and stored data

| Crate                 | Responsible for                                            |
| --------------------- | ---------------------------------------------------------- |
| `hotdesk-disk`        | Disks of VMs: the one for the system, new ones, and clones |
| `hotdesk-archive`     | Writing files into the file system of a new disk           |
| `hotdesk-disk-mount`  | The script that mounts such a disk in the VM               |
| `hotdesk-nix-package` | Giving a VM a package from the Nix store of the host       |
| `hotdesk-shell-disk`  | The disks with prepared dev shells                         |
| `hotdesk-builds`      | The folder in which VMs keep what Nix has built            |
| `hotdesk-cache`       | Caches between sessions, and where they can appear in a VM |
| `hotdesk-states`      | States of agents that only VMs use                         |
| `hotdesk-system`      | Updated systems for VMs, and which one new sessions use    |
| `hotdesk-agents`      | Installed agents, and how a VM gets them                   |

### The VM's platforms

| Crate                      | Responsible for                                                         |
| -------------------------- | ----------------------------------------------------------------------- |
| `hotdesk-vm`               | What hotdesk wants from a VM, whatever provides it: the trait `Backend` |
| `hotdesk-cloud-hypervisor` | Linux: VMs with KVM, and the program that starts them                   |
| `hotdesk-mac`              | macOS: describes the VM for the helper                                  |
| `hotdesk-mac-vm`           | macOS: the helper, whose process is the VM                              |
| `hotdesk-virtualization`   | macOS: a safe interface for Apple's framework                           |
| `hotdesk-backend`          | Chooses one of the two platforms. The only place that does              |

### Connections

| Crate             | Responsible for                                                               |
| ----------------- | ----------------------------------------------------------------------------- |
| `hotdesk-chunks`  | Passing on TCP connections between VM and host without losing their end       |
| `hotdesk-proxy`   | The network of a VM: connects to what the VM asks for, if it may              |
| `hotdesk-ports`   | Ports of the host that lead to a VM                                           |
| `hotdesk-relay`   | Connections to the VM that do not hold up others when a program takes nothing |
| `hotdesk-connect` | The helper that ssh runs to reach a VM's socket                               |
| `hotdesk-bridge`  | The other side of proxy and ports. Runs in the VM                             |

### Terminal, pasting and editor

| Crate                    | Responsible for                                                              |
| ------------------------ | ---------------------------------------------------------------------------- |
| `hotdesk-terminal`       | Putting the user's terminal back in order                                    |
| `hotdesk-suspend`        | Stopping hotdesk together with the program in the VM, for the user's shell   |
| `hotdesk-dialog`         | Asking the user something while a program uses the terminal                  |
| `hotdesk-input`          | Passing on what the user types, and noticing hotdesk's own keys              |
| `hotdesk-clipboard`      | The helper that copies images and files from the clipboard                   |
| `hotdesk-paste`          | Giving the VM what the user pastes                                           |
| `hotdesk-editor`         | Opening files of the VM in the user's editor                                 |
| `hotdesk-editor-request` | The editor that programs in the VM find, which asks the host. Runs in the VM |

### A session

| Crate             | Responsible for                                                            |
| ----------------- | -------------------------------------------------------------------------- |
| `hotdesk-setup`   | Applying a plan in the VM, and storing what it keeps: the scripts for root |
| `hotdesk-run`     | The folder and the VM process of one run, and cleaning up after a crash    |
| `hotdesk-running` | Which sessions run, and what they say about themselves                     |
| `hotdesk-control` | How other commands talk to a running session                               |
| `hotdesk-usage`   | How much CPU and memory the running VMs use                                |
| `hotdesk-session` | The whole life of a VM, for a session or for preparing a disk              |
| `hotdesk-exec`    | Another program in the VM of a running session                             |

### Settings and the user's decisions

| Crate                   | Responsible for                                                          |
| ----------------------- | ------------------------------------------------------------------------ |
| `hotdesk-config`        | All settings, the files they come from, and how these are merged         |
| `hotdesk-agent-account` | What is known about an agent's login and its server before a session     |
| `hotdesk-access`        | What settings give a VM, for the question about project files            |
| `hotdesk-accepted`      | Which settings of project files the user has accepted                    |
| `hotdesk-projects`      | Which group a project belongs to, and which profiles may start there     |
| `hotdesk-trust`         | Which projects the user trusts in an agent                               |
| `hotdesk-dev-shell`     | Finding the dev shell of a project, and everything that decides about it |

### What a VM gets from the host

Each of these makes rules.

| Crate                | Responsible for                                                              |
| -------------------- | ---------------------------------------------------------------------------- |
| `hotdesk-folders`    | Which folders of the host a VM sees, and what no VM may be able to change    |
| `hotdesk-files`      | Copies of single files that the user names, and opening files without links  |
| `hotdesk-variables`  | Environment variables of the user                                            |
| `hotdesk-git`        | Git's settings, and what makes Git work in the VM                            |
| `hotdesk-extensions` | The extensions `[docker]`, `[kvm]`, `[nix]` and `[rosetta]`, one module each |
| `hotdesk-toolchains` | The extensions that only consist of caches, such as `[cargo]`                |

### Agents

| Crate                         | Responsible for                                                           |
| ----------------------------- | ------------------------------------------------------------------------- |
| `hotdesk-state-files`         | Reading an agent's state folder on the host, and copying what it links to |
| `hotdesk-surroundings`        | What an agent is told about its VM                                        |
| `hotdesk-claude`              | Claude Code: its state and settings in a VM                               |
| `hotdesk-antigravity`         | Antigravity: the same                                                     |
| `hotdesk-download`            | Fetching and unpacking files that nobody has checked yet                  |
| `hotdesk-release`             | What the versions of all agents have in common                            |
| `hotdesk-claude-release`      | Finding, checking and installing versions of Claude Code                  |
| `hotdesk-antigravity-release` | The same for Antigravity                                                  |
| `hotdesk-agent-install`       | Keeping an agent installed and up to date                                 |

### The command and what works in the background

| Crate                   | Responsible for                                                                        |
| ----------------------- | -------------------------------------------------------------------------------------- |
| `hotdesk`               | The command: reads the settings, puts everything together, and shows results           |
| `hotdesk-storage`       | For the command: all data that can be created again as one list, and what of it can go |
| `hotdesk-update-agent`  | Looks for a new version of an agent in the background                                  |
| `hotdesk-update-system` | Installs security updates for the VM's system in the background, in its own VM         |

The helpers for one topic, such as `hotdesk-connect`, are listed there.

## What the program and the image agree on

The image is built by [`nix/vm-image`](../nix/vm-image). What the host can rely on is written at the top of its
[`default.nix`](../nix/vm-image/default.nix), and that list is the contract. Whoever changes one side has to change
the other one and that list. Only the end-to-end tests find a difference. An image of the user can be older than the
program, and nothing notices that either.

| What                                                                                                      | On the host                                                                                         | In the image                                                                                |
| --------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------- |
| Names of the files in the image's folder                                                                  | `hotdesk-session`, the command `hotdesk`                                                            | [`build.sh`](../nix/vm-image/build.sh)                                                      |
| The line on the console that says that the VM is ready                                                    | `hotdesk-session`, `console.rs`                                                                     | `hotdesk-ready.service`                                                                     |
| The vsock ports for ssh, the clock, the proxy and ports                                                   | `hotdesk-session`, `start.rs`                                                                       | The sockets and services in [`files/etc/systemd`](../nix/vm-image/files/etc/systemd/system) |
| How connections are sent over vsock                                                                       | `hotdesk-proxy`, `hotdesk-ports`                                                                    | `hotdesk-bridge`. Both use `hotdesk-chunks`                                                 |
| The file that says that the network is ready                                                              | `hotdesk-setup`                                                                                     | `hotdesk-tunnel.service`                                                                    |
| The users `root` and `agent`, and the home folder                                                         | `hotdesk-rules`                                                                                     | `build.sh`                                                                                  |
| Where a pasted image is                                                                                   | `hotdesk-paste`                                                                                     | `wl-paste` in [`files/usr/lib/hotdesk`](../nix/vm-image/files/usr/lib/hotdesk)              |
| The editor and the variable with its socket                                                               | `hotdesk-editor`, the command `hotdesk`                                                             | `hotdesk-editor-request`                                                                    |
| Nix: more settings, and saving what was built                                                             | `hotdesk-extensions`                                                                                | `build-done` and `save-builds` in `files/usr/lib/hotdesk`                                   |
| Where the disk of a dev shell is, and registering its packages                                            | `hotdesk-shell-disk`                                                                                | `hotdesk-dev-shell.service`, `register-dev-shell` in `files/usr/lib/hotdesk`                |
| The list of the image's packages, `/run/hotdesk/system-packages`, which a dev shell cannot describe again | `hotdesk-shell-disk` writes it                                                                      | `register-dev-shell`                                                                        |
| The mark on each folder in `/nix/store`, so that a dev shell adds nothing to the image's packages         | `hotdesk-shell-disk` relies on it                                                                   | `build.sh`                                                                                  |
| Where the disk of an agent is, `/opt/hotdesk/agent`, and registering its packages                         | `hotdesk-agents`, `hotdesk-nix-package`                                                             | `hotdesk-package.service`                                                                   |
| Disks are found by their serial number, because their order can change                                    | `hotdesk-session` gives it, and the scripts of `hotdesk-disk-mount` and `hotdesk-setup` look for it | The kernel shows it in `/sys/block`                                                         |
| Git's settings for programs in the image                                                                  | `hotdesk-git`                                                                                       | `files/etc/hotdesk/git/image`                                                               |
| Starting Docker, and where its data is                                                                    | `hotdesk-extensions`                                                                                | `docker.socket` from Debian                                                                 |
| The word on the kernel's command line that makes the VM drop cached files while it is idle                | `hotdesk-session`, `start.rs`                                                                       | `hotdesk-return-memory.service`                                                             |
| Tidying up after packages were installed                                                                  | `hotdesk-update-system`                                                                             | `tidy` in `files/usr/lib/hotdesk`                                                           |

The image also contains `hotdesk-bridge`, `hotdesk-editor-request` and the crates that they use. A change there makes a new
image, and [`bridge.nix`](../nix/vm-image/bridge.nix) has to name every crate that they need.

## What on the host decides about the next VM

Nothing that a VM can write may change what the next one is allowed to do, see the
[principles](../specs/overview.md#principles) and the [known gaps](../specs/overview.md#trust-model). These are all
places on the host that hotdesk reads to decide about a VM. **Whoever makes hotdesk read another one has to protect it as well, and add
it here.**

| Place                                                         | What it decides                                                                       | Why a VM cannot use it                                                                                                                                                                 |
| ------------------------------------------------------------- | ------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| The global file                                               | Everything                                                                            | No session starts if a VM could write to it or to a link on the way: `Configuration::check_out_of_reach`                                                                               |
| The project files                                             | Everything except for profiles, project groups, the editor and what is about the host | A VM can change them, so the user accepts each change: `accept.rs`, `hotdesk-accepted`                                                                                                 |
| hotdesk's state folder: `accepted`, `projects`                | The user's answers                                                                    | No VM sees this folder: `Settings::own`, checked by `hotdesk-folders`                                                                                                                  |
| In the same folder: `trusted`                                 | Whether Claude asks if the user trusts a project                                      | A VM reports the answer, so an agent can forge it, which is a known gap. It only counts in VMs and for this repository, which the agent can change anyway: `trust.rs`, `hotdesk-trust` |
| In the same folder: `states`                                  | An agent's state that only VMs use                                                    | A VM gets the content of a single one, and nothing around it: `Folders::own_state`                                                                                                     |
| hotdesk's cache folder                                        | The system, agents, dev shells and caches in the VM                                   | No VM sees this folder either, except for the one with Nix's builds. But much in it comes from VMs, see below                                                                          |
| An agent's state folder of the user                           | The agent's settings, login and history                                               | It can be changed on purpose, which is a known gap. It decides nothing about the VM: `AgentState`                                                                                      |
| Mounts, folders for pasting, and folders of project groups    | What a VM sees, what can be pasted without a question, and which profile may start    | A link on the way to them must not be within reach of a VM: `Configuration::check_out_of_reach`                                                                                        |
| Files for `[files]`, variables from files, and Git's settings | What is copied into the VM                                                            | The same for the way to each file. An agent may only decide about the content: `Folders::follow_to_copy`                                                                               |
| A flake outside of the project                                | The programs in the VM                                                                | The same for its folder: `Folders::usable`                                                                                                                                             |
| The Git data of a repository                                  | Which worktrees and Git folders are mounted                                           | Read without trusting it, by `hotdesk-repository`. What is left is a known gap                                                                                                         |
| The environment of the command                                | Where all of this is, and what is forwarded                                           | It belongs to the user's terminal                                                                                                                                                      |

All of these checks know every folder that a VM of any project could write to: those of this session, the other worktrees
of the repository, and the state folders of all agents, which `agent_state::all` in the command finds.

### What VMs hand back, and later ones get

A VM only ever writes to a clone of a disk or to a new one, but the host keeps some of these for later VMs. **Whatever is on such a
disk or in such a report can come from an agent.** The host never mounts these disks and runs nothing from them.

A VM could also turn its disk into another kind of disk image, which can have another size and content than the file. No
hypervisor may fall for that. On Linux, the format is always named. Apple's framework cannot be told, and looks at the first
bytes, so `is_clean` in `hotdesk-disk` refuses every disk that has something there before it is kept.

| What                                                                                                                  | Who wrote it                      | What protects later VMs                                                                                                                                                                                                                                                                                                                         |
| --------------------------------------------------------------------------------------------------------------------- | --------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Kept disks with caches and with the data of Docker                                                                    | Sessions                          | They go only to sessions with the same owner: the repository, or the key or profile that the user has chosen (`hotdesk-cache`). The VM checks each place for links before it shows a cache (`mount-caches.sh`). Their content is not checked, which is a known gap                                                                              |
| The disk with a prepared dev shell                                                                                    | A VM that ran the project's flake | It goes only to the same project, or to everybody with the same address of a flake. It is mounted read-only, and neither replaces a package of the image nor describes it to Nix: `show-shell.sh`, `register-dev-shell`. Forged packages of the shell itself are a known gap                                                                    |
| `result.json` of that VM: the shell's programs, the files that decide about it, and the commit of a flake on a server | The same                          | The size is limited. The files are only compared, and only inside the flake's folder. The commit has to be plain text and an address on a server, and it stays the same until the user asks for a newer one. The programs only decide which interpreter scripts of the agent's settings get in the VM: `Flake::describe`, `hotdesk-state-files` |
| The disk with an updated system                                                                                       | The VM that updates it            | No agent has ever been in it: it starts from the image, gets nothing of the user, and only reaches Debian's servers, whose signatures `apt` checks. A VM without a network tries it before it is used: `hotdesk-update-system`                                                                                                                  |
| The list of packages of that update                                                                                   | The same                          | It is only shown, and compared by the next update                                                                                                                                                                                                                                                                                               |
| Nix's builds                                                                                                          | Sessions, at any time             | They go only to sessions of the same project. The host opens no file there and follows no link: `hotdesk-builds`                                                                                                                                                                                                                                |
