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

`settings` uses the same schema as the [TOML file](overview.md#all-settings). If `settings` is empty and the
module does not [choose a package](#claude-code) for an agent, it does not write a config file, leaving any
manually managed file untouched. Configuration errors fail the build with the same diagnostics as `hotdesk
doctor --config`, before anything is activated.

The module writes the file into `hotdesk/` in `xdg.configHome`, which is `~/.config` by default. If you set another
folder there, also set `xdg.enable = true`. Otherwise Home Manager does not set `XDG_CONFIG_HOME`, and hotdesk
[looks for the file](overview.md#global-file) in `~/.config` without telling you that there is another one.

macOS cannot build the Linux VM image natively and requires a prebuilt image, for example from hotdesk's
[binary cache](../vm/image.md#binary-cache). Nix only fetches it from a cache if the builder used the exact same versions of
hotdesk and its inputs.

## Claude Code

If you already install Claude Code with Home Manager, sessions use the same version without further
configuration:

```nix
programs.claude-code = {
  enable = true;
  package = pkgs.claude-code;
};
programs.hotdesk.enable = true;
```

Two options control this:

| Option                            | Default                                             |
| --------------------------------- | --------------------------------------------------- |
| `programs.hotdesk.claude.enable`  | The value of `programs.claude-code.enable`          |
| `programs.hotdesk.claude.package` | The Linux version of `programs.claude-code.package` |

If `claude.enable` is off, the module does not choose a version. hotdesk can still run Claude Code and
[downloads it](../agents/installing.md#download). The same happens if you set `claude.package = null`, or if
`programs.claude-code.package` is `null`.

If `settings` already sets `version` or `package` for the `claude` profile, that choice wins over the default. If
you also set `claude.package` yourself, the build fails, because only one of them can count. The exception is
`claude.package = null` together with a `version`, which chooses what hotdesk downloads.

If you set `claude.package` while `claude.enable` is off, the build warns that the package has no effect.

The VM always needs a Linux package. On a Mac, the module finds the Linux version in the same nixpkgs that your
package comes from, however that nixpkgs reaches your configuration. On Linux, it uses your package as it is.

The module never falls back to another version. The build fails if there is no exact Linux counterpart, for
example because you changed the package with an override or wrote your own. Set the Linux package yourself in
that case:

```nix
programs.hotdesk.claude.package = pkgs.pkgsLinux.claude-code;
```

The build also fails if you set a macOS package here, or something that does not say which system it is for, such as
a store path as text. In all these cases, the message suggests `pkgsLinux`.

Claude Code is unfree, so the public Nix cache does not provide it. A Mac therefore needs a Linux builder or a
private binary cache for the package, or `claude.package = null`.

## Antigravity

If you already install Antigravity with Home Manager, sessions use the same version without further
configuration:

```nix
programs.antigravity-cli.enable = true;
programs.hotdesk.enable = true;
```

Two options control this. They work like [those for Claude Code](#claude-code), including how the module finds
the Linux version of a package on a Mac, and when the build fails:

| Option                                 | Default                                                 |
| -------------------------------------- | ------------------------------------------------------- |
| `programs.hotdesk.antigravity.enable`  | The value of `programs.antigravity-cli.enable`          |
| `programs.hotdesk.antigravity.package` | The Linux version of `programs.antigravity-cli.package` |

With `antigravity.package = null`, hotdesk [downloads Antigravity](../agents/antigravity/installing.md)
instead.

`programs.antigravity`, without `-cli`, is the desktop app and has no effect on hotdesk.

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

hotdesk does not run paths through a shell, so the build fails if a path contains a shell expression such as
`$HOME` or `$(...)`. The default paths of agenix are such expressions. Give it a fixed folder for its links
instead, and use its paths as usual:

```nix
age.secretsDir = "${config.xdg.stateHome}/agenix";
programs.hotdesk.settings.env.MY_TOKEN.file = config.age.secrets.my-token.path;
```

The folder that contains `secretsDir`, usually `~/.local/state`, has to exist, because agenix does not create it.
After a login, the link only works once agenix has run. The decrypted secrets themselves stay in the temporary
folder that agenix uses by default.

## Later

- Dedicated NixOS and nix-darwin modules, if they offer capabilities beyond Home Manager
