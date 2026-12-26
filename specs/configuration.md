# Configuration

_Milestones "Configuration", "Profiles" and "Nix modules"._

Configuration is written in TOML. Environment variables and command-line options are for
exceptions, not for describing a project.

## Sources

Later sources win:

1. Built-in defaults
2. The global file: what belongs to the user or the machine
3. The project file: what one project needs
4. Environment variables
5. Command-line options

### Global file

`~/.config/hotdesk/config.toml`, or the file named by `HOTDESK_CONFIG`. It does not have to exist, unless the
variable names it. The file can be a link, for example into the Nix store.

Users of Home Manager can let it [write this file](#nix-modules).

### Project file

The file named by `HOTDESK_PROJECT_CONFIG`. **There is no search for project files.** The
variable is usually set by the project's `.envrc`:

```sh
export HOTDESK_PROJECT_CONFIG=~/Development/my-project/hotdesk.toml
```

The file therefore lives outside the project, for example next to several worktrees or in the user's
configuration folder. hotdesk does not pick up a file from the project by itself, because an agent can write
to it.

### Out of reach of every VM

**hotdesk refuses to start if the VM could change one of the files**, or if it is in any worktree of the
repository. Otherwise an agent could give the next VM access to more of the host.

- **Everything that the VM can write to counts**: the project, added folders, mounts from the files themselves,
  and the agent's state. A link on the way to a file counts as well. Second paths to the same file that the
  system of the host offers are refused, because they cannot be compared.
- **This also holds for a global file that does not exist**, because an agent could create it. Somebody who
  works on `~/.config` itself has to name a file elsewhere with `HOTDESK_CONFIG`, which can be empty.
- **hotdesk only knows the folders of this session.** A file in the folder of another project can be changed by
  the agents there.

### What may be in them

Both files accept the same settings, except that profiles and project groups are only allowed in the global
one. A cache in the global file applies to every project, but each project still has its own.

### Environment variables

A few settings that often change for a single run have a variable: memory, CPUs, dev shell and image.
Everything else is only available in the files. An empty variable counts as missing.

## Profiles

A profile names an agent and its settings, and is started by that name. Profiles are only possible in the global
file.

- **`claude` is built in.** It can be changed, or disabled and only used as a base.
- **All others inherit from another profile** and only state the differences. That is how they get their agent, so
  a profile that inherits from nothing is an error.
- **A profile can set everything that a file can**, such as variables and memory, and also the folder with the
  agent's state. It wins over the rest of the global file, and the project file wins over it.
- **Mistakes in a profile are errors for every session**, also for those that do not use it.
- **A profile of the user gets no variables for the agent from the host on its own**, only those that the configuration
  names: in the general part, in a profile that it inherits from, or in its own. The same holds for a variable with the
  folder of the agent's state. Otherwise an address or a token for one account would reach all others. Only the
  built-in `claude` uses what the host has, see [agent-runtimes](agent-runtimes.md#claude-code).
- **If such a profile passes on a variable that the host does not have, hotdesk says so.** The agent could otherwise
  use another account or address without anybody noticing. The same goes for a pattern such as `ANTHROPIC_*`: it does
  not cover the agent's variables, and each of them has to be named.
- **Each account needs its own `state`.** Without it, a profile of the user works with `~/.claude`, and so with
  the login and the history there.
- **Secrets are not written into the file.** A profile can name a file that is read when the
  agent starts, or an environment variable to pass on.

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

- **A group lists folders.** What is in them belongs to the group, and the innermost folder wins. This is final:
  only the configuration can change it.
- **Every folder of a project is decided by itself, and the profile has to be allowed in all of them.** All worktrees
  of a repository belong to a project, and what the configuration says about one says nothing about the others. An
  agent could otherwise connect a client's folder with a private one. A folder can also contain one of another group,
  and the VM would see that as well.
- **`allowed-in`** names the groups in which the profile starts. In those of **`ask-in`**, hotdesk asks each time
  whether to start it anyway, and Enter means no. In all others it is refused. A profile with neither is not
  limited.
- **For a folder that is in none of these, hotdesk asks once** which group it belongs to, and remembers the answer.
  Then the same rules apply. It asks once per repository, and shows exactly the folders for which it remembers the
  answer. A long list could otherwise hide one of them. An answer also counts for worktrees inside such a folder, also
  if they are added later, but not for those elsewhere.
  hotdesk only asks if the profile is limited, but there are no exceptions, for example for temporary folders. Without
  a terminal, it refuses to start.
- **An answer belongs to a path.** Another project that is moved there later gets the same answer.
- **An answer can only be changed with a command**, see [cli](cli.md#commands). After a refusal, hotdesk does not
  offer to choose again. It names the reason, and for an answer also the command.
- **Added folders count as well**, whether they come from an option or a file, and so does the folder of a dev shell.
  Otherwise a private account could see the files of work through them. hotdesk asks about those without a group in
  the same way, and refuses to start if the profile is not allowed in one of them. A folder from a group in `ask-in`
  is accepted without a question: work may use a public repository as a reference. hotdesk does not ask about
  other worktrees of an added folder, because the VM does not get them. It gets their commits, though, so their groups
  count if they are known. For a dev shell they do not count at all, because the VM only gets a copy of its files.
- **A private profile should never have a client's group in `ask-in`**, because added folders from there would reach the
  private account without a question. For folders that are only a reference, `:ro` is recommended, so that nothing from
  work is written into them.
- **A shell with a profile is limited in the same way**, because the user can start the agent in it. A shell
  without one contains no account, see [cli](cli.md#shells-and-profiles).
- **All of this is optional.** Without groups in the configuration, hotdesk asks nothing and remembers nothing, and
  every profile starts everywhere.
- **Mistakes never open a door.** Groups that do not exist, a folder in two groups, or an answer that cannot be read
  are errors. For a profile with limits, the same goes for a group whose folder does not exist or is found through a
  link that an agent can change. If a client's folder has a new name, its projects would otherwise look unknown.

This protects against mistakes of the user. It is not a protection against somebody who changes the
configuration. hotdesk finds the worktrees of a repository through files that an agent can change, so an agent can hide
one of them. The folder itself is still decided, whatever these files say.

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

[kvm]
enable = true

[rosetta]
enable = true

[docker]
enable = true
```

Mounts, files, variables, caches and ports are the generic rules. Sections such as `[git]` produce them for
a certain tool, see [host-configuration](host-configuration.md). `[kvm]`, `[rosetta]` and `[docker]` are
[extensions](extensions.md).

- **Everything in a list has a name.** A more specific file can therefore replace or switch off a single entry,
  and messages can say which one they mean.
- **`false` switches an entry off** that comes from a more general file, for example `notes = false`.
- **Mounts** appear at the same path as on the host and are writable, like added folders on the command line,
  unless they are `read-only`. The same rules apply to them, see [vm-runtime](vm-runtime.md#mounts). If an
  option names the same folder, the option decides. If two entries do, the folder is writable. A link that an
  agent can change is an error, like for [files](#files-of-the-host).
- **Files** are copied at the start. Without a `target`, a file appears at the same place, relative to the home
  folder if it is in there. See [below](#files-of-the-host).
- **Ports** of the VM are available on the host, see [networking](networking.md#ports-on-the-host). If the same port has
  several names, it is still only one. An [exclusive](networking.md#exclusive-ports) one belongs to one session alone. If
  one of several names is exclusive, the port is, so that nobody gets more than was meant.
- **Variables** have a fixed value, are read from a file when the VM starts, or are passed on from the host. If
  they are passed on, a name can end with `*`, which stands for everything that starts like this.
- **A file for a variable contains only its value.** A line break at the end does not count.

### Variables

- **An exact name wins over everything else:** over the dev shell, patterns, and what hotdesk sets or passes on
  itself, such as the editor. With `false`, the session does not have the variable at all. Only a
  [shell without a profile](cli.md#shells-and-profiles) never gets the agent's variables.
- **A pattern only adds variables that nobody else sets.** It gives way to the dev shell and to hotdesk, and leaves
  the agent's variables to the rules for [the agent](agent-runtimes.md#claude-code). A profile of the user has to name
  each of them. With `false`, a pattern only
  switches off the same pattern from a more general file.
- **Some variables cannot be changed**, because the session depends on them: the user, the terminal, the shell and its search
  path, folders for temporary files, the proxy, SSH, and what hotdesk needs for Git, for itself and for the
  agent's state. Naming one is an error, and patterns leave them out. Git can be configured with a
  [file](#files-of-the-host).
- **A variable that the host does not have is not set.** This is no error, but see [profiles](#profiles).
- **Only sessions get them.** The VM that prepares a dev shell does not, and it does not get mounts or files
  either.
- **Secrets are read as late as possible**, but a missing file is noticed early. For links, the same holds as for
  [other files of the host](#files-of-the-host).
- On the host, values are not visible to other users, and hotdesk never prints one that comes from a file or is
  passed on.

### Files of the host

- **A copy only goes where nothing else is.** It cannot replace a file that hotdesk generates, such as Git's
  configuration or Claude's own state, and cannot be in a mounted folder or a cache. A Git configuration in the
  home folder is possible, and has priority over the generated one.
- **It cannot be in a folder of the VM's system**, such as `/etc`. hotdesk relies on what is there. A file from
  such a folder of the host needs a `target`.
- **It has to be a file.** Folders can be mounted. A program stays executable. The size is limited, because the
  copy would slow down every start.
- **A link that an agent can change is an error**, because the agent could then choose any file of the user.
  This covers links in everything that the session can write to, and in other worktrees. Links elsewhere are
  followed, for example into the Nix store, also if an agent in another project can change them.
- **The file itself can be in a folder that an agent can write to.** The agent then decides what the next VM
  gets, but it can only choose what it has written itself.
- **Mistakes show at the start**, before a dev shell is prepared. The content is read as late as possible.

## Caches

_Milestone "Simple cache"._ Without this section, there are no caches.

```toml
[caches]
cargo-registry = "~/.cargo/registry"
cargo-git = "~/.cargo/git"
build = "target"
```

- **The name** identifies the cache, also if its path changes later. It consists of
  letters, digits, hyphens and underscores.
- **The value is a path in the VM.** There is no path on the host, because hotdesk decides where a cache is
  kept. For a folder of the host, use a mount.
- **A relative path starts at the project**, in whichever worktree the session runs. This is an exception,
  because the path does not refer to a file next to the configuration.
- There is no variable or option for caches, because they describe a project and not a single run.

### Who shares a cache

_Milestone "Better caches"._ A cache can have a key. Sessions with the same key share it:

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
| any other   | All projects that set the same key. It consists of the same characters as a name   |

- **The built-in keys start with a colon.** A mistake in one of them is therefore an error, and not a new key.
- **The key and the name together identify a cache.** Two projects that share one need the same name for it, but can
  have it at different paths.
- **Projects with a common key can influence each other** through what is in the cache. Without a key, they cannot.
- With another key, a cache starts empty. What was saved under the old one stays until it is deleted.

There is also `type`, which says what happens if several sessions use a cache at the same time. `copy` is the default and
the only type so far. How it works is described in [storage](storage.md#simple-cache).

## Nix modules

_Milestone "Nix modules"._ The flake has a module for Home Manager. It installs hotdesk and writes the
[global file](#global-file), also where Home Manager is part of NixOS or nix-darwin.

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
- **Several modules add up**, for example a shared base and one for a single machine. This follows the rules of Nix
  and happens before hotdesk sees the file: tables are merged, also within an entry, and lists are joined. A second
  module can therefore add a folder to a project group, but one that names other groups in `allowed-in` allows more and
  not less.
- **If two modules disagree about a value, the build fails.** That includes `false` in one of them and a table in the
  other. `lib.mkForce` decides, and also replaces a whole list or entry.
- **Secrets do not belong in the Nix store**, where every user of the computer can read them. Only the paths of secret files
  go into the settings, as a text in quotes. Without the quotes, Nix would copy the file, so such a path is an error
  everywhere except in `files`. A variable cannot be read from a file in the store at all. A secret that is itself
  written into the settings is not noticed.
- **`files` can copy a file that is next to the Nix configuration**, if it is not secret. It needs a `target`, because
  the VM has a store of its own at the same place.
- **The user's environment in the VM** is not part of this yet, see
  [host-configuration](host-configuration.md#personal-layer).
- A prebuilt image is only found if it was built with the same inputs, see
  [vm-image](vm-image.md#building-it).

### Later

- Modules for NixOS and nix-darwin, if they add something

## Rules

- Single values and entries with the same name replace each other. An entry is replaced as a whole. Entries with
  different names add up.
- From general to specific, the order is: global settings, profile, project, environment,
  options.
- Inheriting from a disabled profile is allowed. Being disabled is not inherited.
- Relative paths start at the file that contains them, except for those of [caches](#caches).
- Names use hyphens, like Cargo's files and hotdesk's own options.
- Unknown settings are errors, and so is a variable that points to a missing file.
- `hotdesk config` prints the final configuration and where each value came from. It names files with secrets but
  does not read them, and does not show the values of variables that are passed on. Options before it have the
  same effect as for a session. It does not check what the settings name: whether folders and other files exist, and
  whether everything fits together, is found out at the start of a session, or by [`hotdesk doctor`](cli.md#doctor).
