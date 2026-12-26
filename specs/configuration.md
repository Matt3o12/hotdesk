# Configuration

Configuration is written in TOML. Environment variables and command-line options are for
exceptions, not for describing a project.

## Sources

Later sources win:

1. Built-in defaults
2. The global file: what belongs to the user or the machine
3. The chosen [profile](#profiles), which is a part of the global file
4. The project file: what one project needs
5. Environment variables, for what often changes for a single run: memory, CPUs and dev shell. An empty one counts
   as missing
6. Command-line options

Both files accept the same settings, except that profiles and project groups are only possible in the global one.

### Global file

`~/.config/hotdesk/config.toml`, or the file named by `HOTDESK_CONFIG`. It does not have to exist, unless the
variable names it. The file can be a link, for example into the Nix store.

Users of Home Manager can let it [write this file](#nix-modules).

### Project file

The file named by `HOTDESK_PROJECT_CONFIG`. **There is no search for project files**, because an agent can write to
the project. The variable is usually set by the project's `.envrc`:

```sh
export HOTDESK_PROJECT_CONFIG=~/Development/my-project/hotdesk.toml
```

The file therefore lives outside the project, for example next to several worktrees or in the user's
configuration folder.

### Out of reach of every VM

**hotdesk refuses to start if the VM could change one of the files**, or if it is in any worktree of the
repository. Otherwise an agent could give the next VM access to more of the host.

- **Everything that the VM can write to counts**: the project, added folders, mounts from the files themselves,
  and the agent's state. A link on the way to a file counts as well. If hotdesk cannot be sure where a path leads, it
  refuses it.
- **This also holds for a global file that does not exist**, because an agent could create it. Somebody who
  works on `~/.config` itself has to name a file elsewhere with `HOTDESK_CONFIG`, which can be empty.
- **hotdesk only knows the folders of this session.** A file in the folder of another project can be changed by
  the agents there.

## Rules

- **Everything in a list has a name.** A more specific file can therefore replace or switch off a single entry,
  and messages can say which one they mean.
- **Entries with different names add up.** One with the same name is replaced as a whole.
- **`false` switches an entry off** that comes from a more general source, for example `notes = false`.
- **Relative paths start at the file that contains them**, except for those of [caches](#caches). `~` is the home
  folder.
- **Unknown settings are errors**, and so is a variable that points to a missing file.
- **`hotdesk config` prints the final configuration** and where each value came from. It never shows a value that is read
  from a file or passed on from the host. Whether everything that is named exists and fits together is found out at the
  start of a session, or by [`hotdesk doctor`](cli.md#doctor).

## A project

```toml
memory = "16G"
cpus = 8
dev-shell = "~/shells#my-project"

[mounts]
notes = "~/notes"
reference = { path = "~/reference-data", read-only = true }

[files]
ripgrep = "~/.config/ripgrep/config"
npm = { source = "~/.config/vm/npmrc", target = "~/.npmrc" }

[env]
RUST_LOG = "debug"
MY_TOKEN = { file = "~/.secrets/token" }
"RUST_*" = { forward = true }

[caches]
downloads = "~/.cache/some-tool"

[ports]
web = 3000
login = { port = 8443, exclusive = true }

[git]
copy-ignore = true      # the default
other-worktrees = true  # the default

[docker]
enable = true
```

| Setting                                          | Meaning                                                                                                                                       |
| ------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------- |
| `memory`, `cpus`                                 | The size of the VM. Small by default, and never more than the host has                                                                        |
| `dev-shell`                                      | Which [dev shell](dev-shells.md#choosing-the-shell) to use, or `none`                                                                         |
| `[mounts]`                                       | Folders of the host, see [below](#mounts)                                                                                                     |
| `[files]`                                        | Copies of [files of the host](#files-of-the-host)                                                                                             |
| `[env]`                                          | [Variables](#variables)                                                                                                                       |
| `[caches]`                                       | Folders that survive a session, see [below](#caches)                                                                                          |
| `[ports]`                                        | [Ports](networking.md#ports-on-the-host) of the VM that are available on the host                                                             |
| `[git]`                                          | Whether the VM gets the user's [ignore rules](host-configuration.md#git), and whether it can read the [other worktrees](vm-runtime.md#mounts) |
| `[docker]`, `[kvm]`, `[rosetta]`, `[nix.caches]` | [Extensions](extensions.md)                                                                                                                   |

If the same port has several names and one of them is [exclusive](networking.md#exclusive-ports), the port is, so that
nobody gets more than was meant.

### Mounts

Mounts appear at the same path as on the host and are writable, like added folders on the command line, unless they are
`read-only`. The [same rules](vm-runtime.md#mounts) apply to them. If an option names the same folder, the option decides.
If two entries do, the folder is writable.

### Variables

A variable has a fixed value, is read from a file, or is passed on from the host. If it is passed on, a name can end with
`*`, which stands for everything that starts like this.

- **An exact name wins over everything else**, also over the dev shell and what hotdesk sets itself, such as the
  editor. With `false`, the session does not have the variable at all. Only a
  [shell without a profile](cli.md#shells-and-profiles) never gets the agent's variables.
- **A pattern only adds variables that nobody else sets.** It never covers those of [the agent](agent-runtimes.md#claude-code).
  With `false`, it only switches off the same pattern from a more general source.
- **Some variables cannot be changed**, because the session depends on them, such as `PATH`, `HOME` and those for the
  proxy. Naming one is an error, and patterns leave them out. Git can be configured with a [file](#files-of-the-host).
- **Passing on a variable that the host does not have changes nothing.** This is no error, but see [profiles](#profiles).
- **Only sessions get them.** The VM that prepares a dev shell does not, and it does not get mounts or files
  either.
- **A file for a variable contains only its value.** A line break at the end does not count. The same holds for links as
  for [other files of the host](#files-of-the-host).
- **Values are not visible to other users of the host.**

### Files of the host

Files are copied at the start. Without a `target`, a file appears at the same place, relative to the home folder if it is
in there.

- **A copy only goes where nothing else is.** It cannot replace a file that hotdesk generates, such as Claude's own
  state, and cannot be in a mounted folder, a cache, or a folder of the VM's system such as `/etc`. A Git configuration in
  the home folder is possible, and has priority over the generated one.
- **It has to be a file**, and its size is limited, because the copy would slow down every start. Folders can be mounted.
  A program stays executable.
- **A link that an agent can change is an error**, because the agent could then choose any file of the user.
  This covers links in everything that the session can write to, and in other worktrees. Links elsewhere are
  followed, for example into the Nix store, also if an agent in another project can change them.
- **The file itself can be in a folder that an agent can write to.** The agent then decides what the next VM
  gets, but it can only choose what it has written itself.

## Caches

A cache is a folder that only VMs see and that survives them. How caches work is described in
[storage](storage.md#simple-cache). Without this section, there are none.

```toml
[caches]
cargo-registry = "~/.cargo/registry"
build = "target"
```

- **The name** identifies the cache, also if its path changes later.
- **The value is a path in the VM.** There is no path on the host, because hotdesk decides where a cache is
  kept. For a folder of the host, use a mount.
- **A relative path starts at the project**, in whichever worktree the session runs, because it does not refer to a file
  next to the configuration.
- **A cache in the global file applies to every project**, but each project still has its own.
- There is no variable or option for caches, because they describe a project and not a single run.

### Who shares a cache

A cache can have a key. Sessions with the same key share it:

```toml
[caches]
cargo-registry = "~/.cargo/registry"                  # the short form means ":repo"
build = { path = "target", key = ":worktree" }
npm = { path = "~/.npm", key = ":global" }
models = { path = "~/.cache/models", key = "work" }   # a key of one's own
```

| Key         | Who shares the cache                                                               |
| ----------- | ---------------------------------------------------------------------------------- |
| `:repo`     | All worktrees of a repository. A project without Git has it to itself. The default |
| `:worktree` | Only sessions in the same worktree. Without Git, it is the same as `:repo`         |
| `:global`   | All projects of the user that set this key                                         |
| any other   | All projects that set the same key                                                 |

- **The built-in keys start with a colon.** A mistake in one of them is therefore an error, and not a new key.
- **The key and the name together identify a cache.** Two projects that share one need the same name for it, but can
  have it at different paths.
- **Projects with a common key can influence each other** through what is in the cache, also if they belong to
  different [groups](#project-groups). Without one, they cannot.
- With another key, a cache starts empty. What was saved under the old one stays until it is deleted.

There is also `type`, which says what happens if several sessions use a cache at the same time. So far, it can only be
`copy`: [each session has its own](storage.md#simple-cache).

## Profiles

A profile names an agent and its settings, and is [started by that name](cli.md#starting-an-agent).

One account:

```toml
[profiles.claude]
memory = "4G"
```

Two accounts and no plain `claude`:

```toml
[profiles.claude]
enable = false

[profiles.claude-private]
inherits = "claude"
state = "~/.local/state/claude/private"

[profiles.claude-work]
inherits = "claude"
state = "~/.local/state/claude/work"

[profiles.claude-work.env]
ANTHROPIC_BASE_URL = "https://llm.example.com"
ANTHROPIC_AUTH_TOKEN = { file = "~/.secrets/llm-token" }
```

- **`claude` is built in.** It can be changed, or disabled and only used as a base.
- **All others inherit from another profile** and only state the differences. That is how they get their agent, so
  a profile that inherits from nothing is an error. Being disabled is not inherited.
- **A profile can set everything that a file can**, and also the folder with the agent's `state`.
- **Each account needs its own `state`.** Without it, a profile of the user works with `~/.claude`, and so with
  the login and the history there.
- **A profile of the user only gets the agent's variables that the configuration names**, each by its full name.
  Otherwise an address or a token for one account would reach all others. Only the built-in `claude` uses what the host
  has, see [agent-runtimes](agent-runtimes.md#claude-code).
- **If such a profile passes on a variable that the host does not have, hotdesk says so.** The agent could otherwise
  use another account or address without anybody noticing. The same goes for a pattern such as `ANTHROPIC_*`, which has
  no effect here.
- **Secrets do not have to be in the configuration.** It can name a file that is read when the agent starts, or a
  variable to pass on.
- **Mistakes in a profile are errors for every session**, also for those that do not use it.

### Project groups

A profile can be limited to certain projects, so that a private account is never used for work by accident.

```toml
[project-groups]
work = ["~/Development/work"]
personal = ["~/Development/personal", "~/notes"]

[profiles.claude-private]
inherits = "claude"
allowed-in = ["personal"]

[profiles.claude-work]
inherits = "claude"
allowed-in = ["work"]
ask-in = ["personal"]
```

- **A group lists folders.** What is in them belongs to the group, and the innermost folder wins. Only the configuration
  can change this.
- **`allowed-in`** names the groups in which the profile starts. In those of **`ask-in`**, hotdesk asks each time
  whether to start it anyway. In all others it is refused. A profile with neither is not limited. Each of the two is
  inherited by itself.
- **The profile has to be allowed in every folder of a project**, which includes all worktrees of the repository and
  folders of other groups inside it. Each is decided by itself, because an agent could otherwise connect a client's folder
  with a private one.
- **For folders that are in no group, hotdesk asks once** which one they belong to, and remembers the answer. It shows
  exactly the folders that get the answer. Worktrees inside such a folder are included, also if they are added later, but
  not those elsewhere. Without a terminal, hotdesk refuses to start.
- **An answer belongs to a path**, and can only be changed with a [command](cli.md#project-groups). Another project that
  is moved there later gets the same answer.
- **Added folders count as well**, and so does the folder of a dev shell. Otherwise a private account could see the files
  of work through them. A folder from a group in `ask-in` is accepted without a question: work may use a public
  repository as a reference.
- **The other worktrees of an added folder only count if their group is known**, because the VM gets their commits but not
  their files. For a dev shell they do not count at all, because the VM only gets a copy of its files.
- **A private profile should never have a client's group in `ask-in`**, because added folders from there would reach the
  private account without a question. For folders that are only a reference, `:ro` is recommended, so that nothing from
  work is written into them.
- **A shell with a profile is limited in the same way**, because the user can start the agent in it. A shell
  without one contains no account, see [cli](cli.md#shells-and-profiles).
- **All of this is optional.** Without limits, hotdesk asks nothing, and every profile starts everywhere.
- **Mistakes never open a door.** A profile that names an unknown group is always an error. A profile with limits also
  does not start if a folder is in two groups, does not exist or is found through a link that an agent can change, or if
  the answers cannot be read. If a client's folder has a new name, its projects would otherwise look unknown.

This protects against mistakes of the user. It is not a protection against somebody who changes the
configuration. hotdesk finds the worktrees of a repository through files that an agent can change, so an agent can hide
one of them. The folder itself is still decided, whatever these files say.

## Nix modules

The flake has a module for Home Manager. It installs hotdesk and writes the [global file](#global-file), also where Home
Manager is part of NixOS or nix-darwin.

```nix
{
  imports = [ hotdesk.homeModules.default ];

  programs.hotdesk = {
    enable = true;
    settings = {
      profiles.work = {
        inherits = "claude";
        state = "~/.local/state/claude/work";
        allowed-in = [ "work" ];
      };
      project-groups.work = [ "~/dev/work" ];
    };
  };
}
```

- **The settings are the same as in the file**, so there is no second set of options to maintain. Without any, there
  is no file, and one written by hand can stay.
- **Mistakes stop the build**, before anything changes, with the same message as from
  [`hotdesk doctor --config`](cli.md#doctor).
- **Several modules add up**, for example a shared base and one for a single machine. This follows the rules of Nix and
  not [those of hotdesk](#rules): tables are merged, also within an entry, and lists are joined. A second module that names
  other groups in `allowed-in` therefore allows more and not less.
- **If two modules disagree about a value, the build fails.** `lib.mkForce` decides, and also replaces a whole list or
  entry.
- **Secrets do not belong in the Nix store**, where every user of the computer can read them. Only the paths of secret files
  go into the settings, as a text in quotes. Without the quotes, Nix would copy the file, so such a path is an error
  everywhere except in `files`. A variable cannot be read from a file in the store at all. A secret that is itself written into the settings is not noticed.
- **`files` can copy a file that is next to the Nix configuration**, if it is not secret. It needs a `target`, because
  the VM has a store of its own at the same place.
- **The user's environment in the VM** is not part of this yet, see
  [host-configuration](host-configuration.md#personal-layer).
- A prebuilt image is only found if it was built with the same inputs, see
  [vm-image](vm-image.md#building-it).

### Later

- Modules for NixOS and nix-darwin, if they add something
