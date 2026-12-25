# Configuration

_Milestones "Configuration", "Profiles" and "Nix modules"._

Configuration is written in TOML. Environment variables and command-line options are for
exceptions, not for describing a project.

## Sources

Later sources win:

1. Built-in defaults
2. The global file: everything that belongs to the user or the machine, such as profiles
3. The project file: what one project needs, such as memory, dev shell and mounts
4. Environment variables
5. Command-line options

### Global file

`~/.config/hotdesk/config.toml`, or the file named by `HOTDESK_CONFIG`.

When hotdesk is installed and configured through Nix, the installed command sets
`HOTDESK_CONFIG` to a file in the Nix store. The user can still override the variable.

### Project file

The file named by `HOTDESK_PROJECT_CONFIG`. **There is no search for project files.** The
variable is usually set by the project's `.envrc`:

```sh
export HOTDESK_PROJECT_CONFIG=~/Development/my-project/hotdesk.toml
```

**A file that the VM can write must not be used**, nor one in any worktree of the repository. Otherwise an agent could give the next
VM access to more of the host. hotdesk refuses to start in that case. The file therefore
lives outside the project, for example next to several worktrees or in the user's
configuration folder. This is also the reason why hotdesk does not pick up a file from the
project by itself.

### Environment variables

A few settings that often change for a single run have a variable, such as memory, CPUs,
dev shell and image. Everything else is only available in the files.

## Profiles

A profile names an agent and its settings, and is started by that name. Profiles usually
live in the global file.

- **A profile can inherit from another** and only state the differences.
- **`claude` is built in.** It can be changed, or disabled and only used as a base.
- A profile can set anything an agent needs, such as its state folder and environment
  variables, and also general settings such as memory.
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
env = { ANTHROPIC_BASE_URL = "https://llm.example.com" }
env-files = { ANTHROPIC_AUTH_TOKEN = "~/.secrets/llm-token" }
```

Later, a profile could be limited to certain projects, so that a private account is never
used for work by accident.

## A project

```toml
dev-shell = "~/shells#my-project"
memory = "16G"

[env]
forward = ["RUST_*"]

[[mounts]]
path = "~/reference-data"
read-only = true

[[files]]
source = "~/.config/ripgrep/config"
target = "~/.config/ripgrep/config"

[caches]
downloads = "~/.cache/some-tool"

[git]
copy-ignore = true   # the default
```

Mounts, files and variables are the generic rules. Sections such as `[git]` produce them for
a certain tool, see [host-configuration](host-configuration.md).

The examples show the intended shape. Names may still change until this is built.

## Caches

_Milestone "Simple cache"._ This section arrives before the others: until the milestone "Configuration",
the project file can contain nothing else. Without it, there are no caches.

```toml
[caches]
cargo-registry = "~/.cargo/registry"
cargo-git = "~/.cargo/git"
build = "target"
```

- **The name** identifies the cache within the project, also if its path changes later. It consists of
  letters, digits, hyphens and underscores.
- **The value is a path in the VM.** There is no path on the host, because hotdesk decides where a cache is
  kept. For a folder of the host, use a mount.
- **A relative path starts at the project**, in whichever worktree the session runs. This is an exception,
  because the path does not refer to a file next to the configuration.
- There is no variable or option for caches, because they describe a project and not a single run.

**Each cache can choose its type.** The short form means `copy`, which is the only type at first. Others are an
error until they exist:

```toml
[caches]
cargo-registry = "~/.cargo/registry"
cargo-git = "~/.cargo/git"
build = { path = "target", type = "pool" }
```

The type is a setting of the cache and not a section of its own, such as `[caches.pool]`. A name then exists
only once, a more specific file can replace the whole entry, and there is room for further
settings.

What each type does is described in [storage](storage.md#simple-cache).

## Nix modules

Other flakes can import hotdesk and configure it for a user or a whole machine.

- **Modules** exist for Home Manager first, and for NixOS and nix-darwin if they add
  something.
- **The settings are the same as in the file.** The module turns them into the global file,
  so there is no second set of options to maintain. Mistakes should show up when the
  configuration is built.
- **Configurations can be layered.** A shared base can define common settings, and a flake
  that imports it adds or disables profiles for one machine.
- **The user's environment in the VM** can be described with Home Manager modules, see
  [host-configuration](host-configuration.md#personal-layer).
- **Secrets never enter the Nix store.** Only paths to secret files do.
- A prebuilt image is only found if it was built with the same inputs, see
  [vm-image](vm-image.md#building-it).

## Rules

- Single values replace each other. Lists of mounts, files and forwarded
  variables add up, and so do caches with different names.
- From general to specific, the order is: global settings, profile, project, environment,
  options.
- Inheriting from a disabled profile is allowed. Being disabled is not inherited.
- Relative paths start at the file that contains them, except for those of [caches](#caches).
- Names use hyphens, like Cargo's files and hotdesk's own options.
- Unknown settings are errors, and so is a variable that points to a missing file.
- hotdesk can print the final configuration and where each value came from.
