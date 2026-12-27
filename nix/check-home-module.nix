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
    };
    project-groups.work = [ "~/dev/work" ];
    mounts.notes.path = "~/notes";
    ports.web = {
      port = 3000;
      exclusive = true;
    };
    dialogs.delay = 1.5;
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
pkgs.runCommandLocal "hotdesk-home-module"
  {
    nativeBuildInputs = [ pkgs.python3 ];
    expected = builtins.toJSON expected;
    passAsFile = [ "expected" ];
  }
  ''
    python3 - ${
      file [
        base
        machine
      ]
    } "$expectedPath" <<'END'
    import json, sys, tomllib
    found, expected = tomllib.load(open(sys.argv[1], "rb")), json.load(open(sys.argv[2]))
    if found != expected:
        sys.exit(f"found:    {found}\nexpected: {expected}")
    END
    grep 'unknown field `memori`' ${mistake}/testBuildFailure.log
    touch $out
  ''
