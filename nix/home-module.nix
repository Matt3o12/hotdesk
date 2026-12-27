# The Home Manager module. It gets this flake, whose package is the default.
self:
{
  config,
  lib,
  options,
  pkgs,
  ...
}:

let
  cfg = config.programs.hotdesk;
  inherit (pkgs.stdenv.hostPlatform) system;
  # VMs have the processor of the host.
  guest = lib.replaceStrings [ "darwin" ] [ "linux" ] system;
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

  claude = config.programs.claude-code or { };
  suggestion = ''
    Set the package for the VM yourself:
      programs.hotdesk.claude.package = pkgs.pkgsLinux.claude-code;
    With null instead, hotdesk downloads Claude Code.'';
  linuxVersion = import ./linux-package.nix {
    inherit lib guest;
    fail =
      reason:
      throw ''
        hotdesk cannot find the Linux version of programs.claude-code.package: ${reason}.
        ${suggestion}'';
  };

  # Whether the user has set the package, and not only gets the default
  isExplicit =
    options.programs.hotdesk.claude.package.highestPrio < (lib.mkOptionDefault null).priority;
  # The user can also choose something in the settings.
  inSettings = lib.filter (name: cfg.settings ? profiles.claude.${name}) [
    "package"
    "version"
  ];
  # A path as text says nothing about this.
  packageSystem = cfg.claude.package.stdenv.hostPlatform.system or cfg.claude.package.system or null;
  chosen = lib.throwIf (packageSystem != guest) ''
    programs.hotdesk.claude.package: the VM needs a package for ${guest}, but ${
      if packageSystem == null then
        "${cfg.claude.package} does not say for which system it is"
      else
        "${lib.getName cfg.claude.package} is one for ${packageSystem}"
    }.
    ${suggestion}'' { profiles.claude.package = "${lib.getBin cfg.claude.package}"; };
  settings =
    if !cfg.claude.enable then
      cfg.settings
    # With null, hotdesk downloads Claude Code, and the settings can say which version.
    else if
      inSettings == [ ] || isExplicit && (cfg.claude.package != null || inSettings != [ "version" ])
    then
      lib.throwIf (inSettings != [ ])
        "Both programs.hotdesk.claude.package and ${
          lib.concatMapStringsSep " and " (
            name: "programs.hotdesk.settings.profiles.claude.${name}"
          ) inSettings
        } choose the Claude Code for sessions. Remove one of them."
        (if cfg.claude.package == null then cfg.settings else lib.recursiveUpdate cfg.settings chosen)
    else
      cfg.settings;

  # An assertion would come too late for somebody who only evaluates the file.
  written =
    lib.throwIf (leaking != [ ])
      ''
        programs.hotdesk.settings: Nix would copy what ${lib.concatStringsSep ", " leaking} names into its store, where everybody can read it.
        Write the path as a text in quotes that is not in the store, such as "~/.secrets/token".''
      (toml.generate "config.toml" settings);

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
        configuration is built. Without any settings and without a package for Claude Code, there is no file.
      '';
    };

    claude = {
      enable = lib.mkOption {
        type = lib.types.bool;
        default = claude.enable or false;
        defaultText = lib.literalExpression "config.programs.claude-code.enable";
        description = ''
          Whether this configuration decides which version of Claude Code sessions use. Otherwise, hotdesk does that. It
          can run Claude Code in both cases.
        '';
      };

      package = lib.mkOption {
        type = lib.types.nullOr lib.types.package;
        default = if claude.package or null == null then null else linuxVersion claude.package;
        defaultText = lib.literalMD "the Linux version of `config.programs.claude-code.package`";
        example = lib.literalExpression "pkgs.pkgsLinux.claude-code";
        description = ''
          The Claude Code for sessions, which has to be a package for Linux, also on a Mac. With `null`, hotdesk
          downloads it.
        '';
      };
    };
  };

  config = lib.mkIf cfg.enable {
    warnings = lib.optional (isExplicit && !cfg.claude.enable && cfg.claude.package != null) ''
      programs.hotdesk.claude.package has no effect, because programs.hotdesk.claude.enable is off.
      Its default is programs.claude-code.enable.'';
    home.packages = [ cfg.package ];
    # hotdesk does not follow XDG_CONFIG_HOME.
    home.file.".config/hotdesk/config.toml" = lib.mkIf (settings != { }) { source = checked; };
  };
}
