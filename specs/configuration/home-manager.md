# Home Manager

The flake of hotdesk contains a module for Home Manager. It installs hotdesk and writes the
[global file](overview.md#global-file). It also works where Home Manager is a part of NixOS or nix-darwin.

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

`settings` has the same names as the [file](overview.md#all-settings). If it is empty, the module writes no
file, and one that was written by hand can stay. A mistake stops the build with the same message as
`hotdesk doctor --config`, before anything changes.

A Mac needs a [prebuilt image](../vm/image.md#building-it) for its VMs. It is only found in a cache if both
computers use the same versions of hotdesk and its inputs.

## Several modules

Settings from several modules are combined by the rules of Nix and not by
[those of hotdesk](overview.md#rules). Entries with the same name are merged and lists are joined, so a second
module that sets `allowed-in` allows more groups and not fewer. If two modules set a different value, the
build fails until one of them uses `lib.mkForce`.

## Secrets and paths

Every user of the computer can read the Nix store, so secrets do not belong in the settings. A secret stays in
a file outside of the store, and the settings contain its path in quotes:

```nix
programs.hotdesk.settings.env.MY_TOKEN.file = "~/.secrets/token";
```

Without quotes, Nix would copy the file into the store. The module refuses such a path, and also a variable
that is read from the store. It does not notice a secret that is itself written into the settings.

The only exception is `files`, which can copy a file that is next to the Nix configuration and not secret. It
needs a `target`, because the VM has a Nix store of its own.

## Later

- Modules for NixOS and nix-darwin, if they add something
