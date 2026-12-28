# Tests of the Home Manager module. The two options that it sets are declared here, so that users of the flake do not
# get Home Manager as an input because of the tests.
{
  pkgs,
  hotdesk,
  homeModule,
}:

let
  inherit (pkgs) lib;

  standIn = {
    options.warnings = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
    };
    options.home = {
      packages = lib.mkOption { type = lib.types.listOf lib.types.package; };
      file = lib.mkOption {
        type = lib.types.attrsOf (
          lib.types.submodule { options.source = lib.mkOption { type = lib.types.path; }; }
        );
        default = { };
      };
    };
    # The real default needs the VM's image.
    config.programs.hotdesk = {
      enable = true;
      package = hotdesk;
    };
  };

  # The home of somebody with this Claude Code, who uses a computer with this system. Home Manager has more options for
  # Claude Code, which do not matter.
  withClaude =
    system: module:
    (lib.evalModules {
      specialArgs.pkgs = packagesFor system [ ];
      modules = [
        standIn
        homeModule
        {
          options.programs.claude-code = {
            enable = lib.mkEnableOption "Claude Code";
            package = lib.mkOption { type = lib.types.nullOr lib.types.package; };
          };
          config.programs.claude-code.enable = lib.mkDefault true;
        }
        module
      ];
    }).config;
  packagesFor =
    system: overlays:
    import pkgs.path {
      inherit system overlays;
      config.allowUnfree = true;
    };
  mac = packagesFor "aarch64-darwin" [ ];
  linux = packagesFor "aarch64-linux" [ ];
  otherNixpkgs =
    system:
    import ./check-other-nixpkgs {
      inherit system;
      config.allowUnfree = true;
      overlays = [ ];
    };
  # What a VM on a Mac gets
  onMac =
    package:
    (withClaude "aarch64-darwin" { programs.claude-code = { inherit package; }; })
    .programs.hotdesk.claude;
  hasLinuxVersion =
    package: expected:
    let
      found = (onMac package).package;
    in
    found.drvPath == expected.drvPath && found.stdenv.hostPlatform.system == "aarch64-linux";
  hasNone = package: !(builtins.tryEval (onMac package).package.drvPath).success;
  inherit (mac) claude-code;

  fileOf = config: config.home.file.".config/hotdesk/config.toml".source;
  # The file of somebody who sets the package for the VM, on the computer that builds this
  fileWith =
    claude: settings:
    withClaude pkgs.stdenv.hostPlatform.system {
      programs = {
        # Never used
        claude-code.package = throw "this is not the package for the VM";
        hotdesk = { inherit claude settings; };
      };
    };
  isWritten =
    claude: settings: (builtins.tryEval (fileOf (fileWith claude settings)).drvPath).success;
  warnings = claude: (fileWith claude { }).warnings;
  # Can be built everywhere, and only claims to be for another system
  claiming =
    system: pkgs.writeTextDir "bin/claude" "" // { stdenv.hostPlatform = { inherit system; }; };
  guest = lib.replaceStrings [ "darwin" ] [ "linux" ] pkgs.stdenv.hostPlatform.system;
  forVm = claiming guest;
  own = {
    profiles = {
      claude.memory = "8G";
      work.inherits = "claude";
    };
  };

  # What a home gets if each of the settings comes from a module of its own.
  home =
    settings:
    (lib.evalModules {
      specialArgs = { inherit pkgs; };
      modules = [
        standIn
        homeModule
      ]
      ++ map (settings: {
        imports = [ homeModule ];
        programs.hotdesk = { inherit settings; };
      }) settings;
    }).config.home;
  file = settings: (home settings).file.".config/hotdesk/config.toml".source;
  isRefused = settings: !(builtins.tryEval (file settings).drvPath).success;

  base = {
    memory = "8G";
    profiles.work = {
      inherits = "claude";
      state = "~/.local/state/claude/work";
      allowed-in = [ "work" ];
      env.TOKEN.file = "~/.secrets/token";
      # Not a path, so nobody expects that something replaces this.
      env.PROMPT = "$(pwd) $ ";
    };
    project-groups.work = [ "~/dev/work" ];
    mounts.notes.path = "~/notes";
    ports.web = {
      port = 3000;
      exclusive = true;
    };
    dialogs.delay = 1.5;
    cargo.enable = true;
    paste.allow = [ "~/Downloads" ];
    nix.caches.work = {
      url = "https://cache.example.org/main";
      public-keys = [ "main:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=" ];
    };
    # Not a secret, so it can be in the store.
    files.npm = {
      source = ./check-home-module.nix;
      target = "~/.npmrc";
    };
  };
  machine = {
    memory = lib.mkForce "16G";
    profiles.claude.enable = false;
    project-groups.work = [ "~/dev/client" ];
    mounts.notes = lib.mkForce false;
  };
  expected = {
    memory = "16G";
    profiles = {
      claude.enable = false;
      inherit (base.profiles) work;
    };
    project-groups.work = [
      "~/dev/client"
      "~/dev/work"
    ];
    mounts.notes = false;
    inherit (base)
      cargo
      dialogs
      nix
      paste
      ports
      ;
    files.npm = {
      source = "${./check-home-module.nix}";
      target = "~/.npmrc";
    };
  };

  mistake = pkgs.testers.testBuildFailure (file [ { memori = "8G"; } ]);

  secret = ./check-home-module.nix;
in
assert (home [ base ]).packages == [ hotdesk ];
assert (home [ ]).file == { };
# Two modules that disagree
assert isRefused [
  base
  { mounts.notes = false; }
];
# Secrets that would end up in the store
assert isRefused [ { env.TOKEN.file = secret; } ];
assert isRefused [ { env.TOKEN = secret; } ];
assert isRefused [ { env.TOKEN.file = "${secret}"; } ];
assert isRefused [ { profiles.claude.env.TOKEN.file = toString secret; } ];
assert isRefused [ { profiles.claude.state = ./.; } ];
assert isRefused [ { project-groups.work = [ ./. ]; } ];
# Paths for a shell. The first two are what agenix uses unless it is told otherwise.
assert isRefused [ { env.TOKEN.file = "$(/bin/getconf DARWIN_USER_TEMP_DIR)/agenix/token"; } ];
assert isRefused [ { profiles.claude.env.TOKEN.file = "\${XDG_RUNTIME_DIR}/agenix/token"; } ];
assert isRefused [ { env.TOKEN.file = "`pwd`/token"; } ];
assert isRefused [ { files.npm = "$HOME/.npmrc"; } ];
# The Linux version of a package is in the nixpkgs that it comes from, however it gets into the configuration.
assert hasLinuxVersion claude-code linux.claude-code;
assert hasLinuxVersion (otherNixpkgs "aarch64-darwin").claude-code
  (otherNixpkgs "aarch64-linux").claude-code;
assert
  let
    pkgs = packagesFor "aarch64-darwin" [ (_: _: { unstable = otherNixpkgs "aarch64-darwin"; }) ];
  in
  hasLinuxVersion pkgs.unstable.claude-code (otherNixpkgs "aarch64-linux").claude-code;
assert
  let
    pkgs = packagesFor "aarch64-darwin" [
      (_: _: { inherit (otherNixpkgs "aarch64-darwin") claude-code; })
    ];
  in
  hasLinuxVersion pkgs.claude-code (otherNixpkgs "aarch64-linux").claude-code;
# Whatever the user has changed would be missing in it.
assert hasNone (claude-code.overrideAttrs { postInstall = "echo changed"; });
assert hasNone (claude-code.override { ripgrep = mac.hello; });
assert hasNone (packagesFor "aarch64-darwin" [ (_: old: { ripgrep = old.hello; }) ]).claude-code;
assert hasNone (mac.runCommand "claude-code" { } "touch $out");
assert hasNone (
  mac.symlinkJoin {
    name = "claude-code";
    paths = [ claude-code ];
  }
);
assert hasNone (claude-code // { meta = { }; });
# On Linux, all of this works, because nobody has to look for another package.
assert
  let
    package = linux.claude-code.overrideAttrs { postInstall = "echo changed"; };
    config = withClaude "aarch64-linux" { programs.claude-code = { inherit package; }; };
  in
  config.programs.hotdesk.claude.package.drvPath == package.drvPath;
# Nothing is written if hotdesk should decide.
assert (onMac null).package == null;
assert (withClaude "aarch64-darwin" { programs.claude-code.package = null; }).home.file == { };
assert (fileWith { package = null; } { }).home.file == { };
assert (fileWith { enable = false; } { }).home.file == { };
assert
  (withClaude "aarch64-darwin" {
    programs.claude-code = {
      enable = false;
      package = mac.hello;
    };
  }).home.file == { };
# Whoever chooses the package twice may not know which one counts. Nobody has to if it is only the default.
assert !(isWritten { package = forVm; } { profiles.claude.package = "${forVm}"; });
assert !(isWritten { package = lib.mkDefault forVm; } { profiles.claude.version = "stable"; });
assert !(isWritten { package = null; } { profiles.claude.package = "${forVm}"; });
assert isWritten { package = null; } { profiles.claude.version = "stable"; };
assert isWritten { } { profiles.claude.version = "stable"; };
assert isWritten { } { profiles.claude.package = "${forVm}"; };
# A package without an effect
assert warnings { package = forVm; } == [ ];
assert warnings { } == [ ];
assert warnings { enable = false; } == [ ];
assert
  warnings {
    enable = false;
    package = null;
  } == [ ];
assert lib.hasInfix "programs.hotdesk.claude.enable" (
  lib.concatStrings (warnings {
    enable = false;
    package = forVm;
  })
);
# Nobody knows for which system a path is.
assert !(isWritten { package = "${pkgs.writeTextDir "bin/claude" ""}"; } { });
# A package that does not run in the VM
assert !(isWritten { package = claiming "aarch64-darwin"; } { });
pkgs.runCommandLocal "hotdesk-home-module"
  {
    nativeBuildInputs = [ pkgs.python3 ];
    expected = builtins.toJSON expected;
    withPackage = builtins.toJSON (lib.recursiveUpdate own { profiles.claude.package = "${forVm}"; });
    passAsFile = [
      "expected"
      "withPackage"
    ];
  }
  ''
    compare() {
      python3 - "$@" <<'END'
    import json, sys, tomllib
    found, expected = tomllib.load(open(sys.argv[1], "rb")), json.load(open(sys.argv[2]))
    if found != expected:
        sys.exit(f"found:    {found}\nexpected: {expected}")
    END
    }
    compare ${
      file [
        base
        machine
      ]
    } "$expectedPath"
    compare ${fileOf (fileWith { package = forVm; } own)} "$withPackagePath"
    grep 'unknown field `memori`' ${mistake}/testBuildFailure.log
    touch $out
  ''
