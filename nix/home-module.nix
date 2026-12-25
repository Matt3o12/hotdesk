# The Home Manager module. It gets this flake, whose package is the default.
self:
{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.programs.hotdesk;
  inherit (pkgs.stdenv.hostPlatform) system;
  toml = pkgs.formats.toml { };

  # Which settings would put a file into the Nix store that may be secret. Everybody can read what is there. Nix
  # copies whatever a path of its own names, which is only useful for `files`.
  leaks =
    at: value:
    let
      inherit (lib) head last length;
      # The same settings are possible in a profile.
      place = if lib.take 1 at == [ "profiles" ] then lib.drop 2 at else at;
      isFile = lib.take 1 place == [ "files" ];
      isSecret = length place == 3 && head place == "env" && last place == "file";
      isStored = lib.hasPrefix builtins.storeDir (toString value);
    in
    if lib.isStringLike value then
      lib.optional (builtins.isPath value && !isFile || isSecret && isStored) (lib.showOption at)
    else if lib.isAttrs value then
      lib.concatLists (lib.mapAttrsToList (name: leaks (at ++ [ name ])) value)
    else if lib.isList value then
      lib.concatMap (leaks at) value
    else
      [ ];
  leaking = leaks [ ] cfg.settings;

  # An assertion would come too late for somebody who only evaluates the file.
  written =
    lib.throwIf (leaking != [ ])
      ''
        programs.hotdesk.settings: Nix would copy what ${lib.concatStringsSep ", " leaking} names into its store, where everybody can read it.
        Write the path as a text in quotes that is not in the store, such as "~/.secrets/token".''
      (toml.generate "config.toml" cfg.settings);

  checked = pkgs.runCommandLocal "hotdesk-config.toml" { } ''
    ${lib.getExe cfg.package} doctor --config ${written}
    cp ${written} $out
  '';
in
{
  _file = ./home-module.nix;
  # A shared configuration and one that builds on it can both import the module.
  key = toString ./home-module.nix;

  options.programs.hotdesk = {
    enable = lib.mkEnableOption "hotdesk, which starts a coding agent in a disposable Linux VM";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${system}.default or (throw "hotdesk does not run on ${system}");
      defaultText = lib.literalMD "the package of hotdesk's flake";
      description = "The package to install. It also checks the settings.";
    };

    settings = lib.mkOption {
      inherit (toml) type;
      default = { };
      example = {
        profiles.work = {
          inherits = "claude";
          state = "~/.local/state/claude/work";
        };
      };
      description = ''
        What to write into `~/.config/hotdesk/config.toml`, with the same structure. Mistakes show when the
        configuration is built. Without any settings, there is no file.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    home.packages = [ cfg.package ];
    # hotdesk does not follow XDG_CONFIG_HOME.
    home.file.".config/hotdesk/config.toml" = lib.mkIf (cfg.settings != { }) { source = checked; };
  };
}
