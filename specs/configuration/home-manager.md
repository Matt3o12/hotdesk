# Home Manager

The hotdesk flake provides a Home Manager module that installs hotdesk and generates the
[global configuration file](overview.md#global-file). It works both standalone and when Home Manager is used
inside NixOS or nix-darwin.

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
      project-groups.work = [ "~/code/work" ];
    };
  };
}
```

`settings` uses the same schema as the [TOML file](overview.md#all-settings). If `settings` is empty, the
module does not write a config file, leaving any manually managed file untouched. Configuration errors fail the
build with the same diagnostics as `hotdesk doctor --config`, before anything is activated.

macOS cannot build the Linux VM image natively and requires a [prebuilt image](../vm/image.md#building-it).
Nix only fetches it from a binary cache if the builder used the exact same versions of hotdesk and its inputs.

## Several modules

When multiple Home Manager modules set `programs.hotdesk.settings`, they are merged using Nix module semantics
rather than [hotdesk's config rules](overview.md#rules). Attribute sets merge recursively and lists
concatenate—so a second module setting `allowed-in` adds allowed groups rather than replacing them. Conflicting
scalar values fail the build unless one uses `lib.mkForce`.

## Secrets and paths

Because the Nix store is world-readable, secrets must not be placed in `settings`. Keep secrets in files
outside the store and reference their paths as strings:

```nix
programs.hotdesk.settings.env.MY_TOKEN.file = "~/.secrets/token";
```

An unquoted Nix path would copy the file into the Nix store. The module rejects Nix store paths for secrets,
and rejects `env.*.file` values that point into the store. It cannot detect a secret written directly as a
literal string in `settings`.

`files` is the one exception: it may copy a non-secret file from the Nix store (such as a config file next to
your Nix configuration), provided you set `target`, because the VM has its own Nix store.

## Later

- Dedicated NixOS and nix-darwin modules, if they offer capabilities beyond Home Manager
