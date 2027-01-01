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
    options.home.packages = lib.mkOption { type = lib.types.listOf lib.types.package; };
    options.xdg.configFile = lib.mkOption {
      type = lib.types.attrsOf (
        lib.types.submodule { options.source = lib.mkOption { type = lib.types.path; }; }
      );
      default = { };
    };
    # The real default needs the VM's image.
    config.programs.hotdesk = {
      enable = true;
      package = hotdesk;
    };
  };

  # The home of somebody who uses a computer with this system, and Home Manager for the agents. It has more options for
  # them, which do not matter.
  homeOn =
    system: module:
    (lib.evalModules {
      specialArgs.pkgs = packagesFor system [ ];
      modules = [
        standIn
        homeModule
        {
          options.programs = lib.genAttrs [ "claude-code" "antigravity-cli" ] (program: {
            enable = lib.mkEnableOption program;
            package = lib.mkOption { type = lib.types.nullOr lib.types.package; };
          });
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

  fileOf = config: config.xdg.configFile."hotdesk/config.toml".source;
  works = value: (builtins.tryEval value).success;
  # Can be built everywhere, and only claims to be for another system
  claiming =
    system: pkgs.writeTextDir "bin/agent" "" // { stdenv.hostPlatform = { inherit system; }; };
  guest = lib.replaceStrings [ "darwin" ] [ "linux" ] pkgs.stdenv.hostPlatform.system;
  forVm = claiming guest;

  # Everything that is the same for all agents: `name` is that of the profile, and `program` that of the package.
  # Returns true, or fails where something is wrong.
  worksFor =
    name: program:
    let
      with' =
        system: module:
        homeOn system {
          imports = [ module ];
          programs.${program}.enable = lib.mkDefault true;
        };
      # What a VM on a Mac gets
      onMac =
        package:
        (with' "aarch64-darwin" { programs.${program} = { inherit package; }; }).programs.hotdesk.${name};
      hasLinuxVersion =
        package: expected:
        let
          found = (onMac package).package;
        in
        found.drvPath == expected.drvPath && found.stdenv.hostPlatform.system == "aarch64-linux";
      hasNone = package: !(works (onMac package).package.drvPath);
      ofMac = mac.${program};

      # The home of somebody who sets the package for the VM, on the computer that builds this
      setting =
        options: settings:
        with' pkgs.stdenv.hostPlatform.system {
          programs = {
            # Never used
            ${program}.package = throw "this is not the package for the VM";
            hotdesk = {
              ${name} = options;
              inherit settings;
            };
          };
        };
      isWritten = options: settings: works (fileOf (setting options settings)).drvPath;
      warnings = options: (setting options { }).warnings;
      profile = values: { profiles.${name} = values; };
    in
    # The Linux version of a package is in the nixpkgs that it comes from, however it gets into the configuration.
    assert hasLinuxVersion ofMac linux.${program};
    assert hasLinuxVersion (otherNixpkgs "aarch64-darwin").${program}
      (otherNixpkgs "aarch64-linux").${program};
    assert
      let
        pkgs = packagesFor "aarch64-darwin" [ (_: _: { unstable = otherNixpkgs "aarch64-darwin"; }) ];
      in
      hasLinuxVersion pkgs.unstable.${program} (otherNixpkgs "aarch64-linux").${program};
    assert
      let
        pkgs = packagesFor "aarch64-darwin" [
          (_: _: { ${program} = (otherNixpkgs "aarch64-darwin").${program}; })
        ];
      in
      hasLinuxVersion pkgs.${program} (otherNixpkgs "aarch64-linux").${program};
    # Whatever the user has changed would be missing in it.
    assert hasNone (ofMac.overrideAttrs { postInstall = "echo changed"; });
    assert hasNone (mac.runCommand program { } "touch $out");
    assert hasNone (
      mac.symlinkJoin {
        name = program;
        paths = [ ofMac ];
      }
    );
    assert hasNone (ofMac // { meta = { }; });
    # On Linux, all of this works, because nobody has to look for another package.
    assert
      let
        package = linux.${program}.overrideAttrs { postInstall = "echo changed"; };
        config = with' "aarch64-linux" { programs.${program} = { inherit package; }; };
      in
      config.programs.hotdesk.${name}.package.drvPath == package.drvPath;
    # Nothing is written if hotdesk should decide.
    assert (onMac null).package == null;
    assert (with' "aarch64-darwin" { programs.${program}.package = null; }).xdg.configFile == { };
    assert (setting { package = null; } { }).xdg.configFile == { };
    assert (setting { enable = false; } { }).xdg.configFile == { };
    assert
      (with' "aarch64-darwin" {
        programs.${program} = {
          enable = false;
          package = mac.hello;
        };
      }).xdg.configFile == { };
    # Whoever chooses the package twice may not know which one counts. Nobody has to if it is only the default.
    assert
      !(isWritten { package = forVm; } (profile {
        package = "${forVm}";
      }));
    assert
      !(isWritten { package = lib.mkDefault forVm; } (profile {
        version = "latest";
      }));
    assert
      !(isWritten { package = null; } (profile {
        package = "${forVm}";
      }));
    assert isWritten { package = null; } (profile {
      version = "latest";
    });
    assert isWritten { } (profile {
      version = "latest";
    });
    assert isWritten { } (profile {
      package = "${forVm}";
    });
    # A package without an effect
    assert warnings { package = forVm; } == [ ];
    assert warnings { } == [ ];
    assert warnings { enable = false; } == [ ];
    assert
      warnings {
        enable = false;
        package = null;
      } == [ ];
    assert lib.hasInfix "programs.hotdesk.${name}.enable" (
      lib.concatStrings (warnings {
        enable = false;
        package = forVm;
      })
    );
    # Nobody knows for which system a path is.
    assert !(isWritten { package = "${pkgs.writeTextDir "bin/agent" ""}"; } { });
    # A package that does not run in the VM
    assert !(isWritten { package = claiming "aarch64-darwin"; } { });
    true;

  inherit (mac) claude-code;
  # Changes that need to know what is in a package
  hasNoLinuxVersion =
    package:
    let
      config = homeOn "aarch64-darwin" {
        programs.claude-code = {
          enable = true;
          inherit package;
        };
      };
    in
    !(works config.programs.hotdesk.claude.package.drvPath);

  # Both agents at once, each with a package of its own
  both = homeOn pkgs.stdenv.hostPlatform.system {
    programs.hotdesk = {
      claude = {
        enable = true;
        package = forVm;
      };
      antigravity = {
        enable = true;
        package = otherForVm;
      };
      settings.profiles = {
        claude.memory = "8G";
        work.inherits = "claude";
        google.inherits = "antigravity";
      };
    };
  };
  otherForVm = pkgs.writeTextDir "bin/other" "" // {
    stdenv.hostPlatform.system = guest;
  };
  expectedOfBoth.profiles = {
    claude = {
      memory = "8G";
      package = "${forVm}";
    };
    antigravity.package = "${otherForVm}";
    work.inherits = "claude";
    google.inherits = "antigravity";
  };

  # What Home Manager makes of somebody's `programs.gemini-cli.enable = true`
  withOldName = homeOn "aarch64-darwin" {
    programs.antigravity-cli = {
      enable = true;
      package = mac.writeTextDir "bin/gemini" "" // {
        pname = "gemini-cli";
      };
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
    }).config;
  file = settings: (home settings).xdg.configFile."hotdesk/config.toml".source;
  isRefused = settings: !(builtins.tryEval (file settings).drvPath).success;

  base = {
    memory = "8G";
    default-profile = "work";
    profiles.work = {
      inherits = "claude";
      aliases = [ "w" ];
      state = "~/.local/state/claude/work";
      allowed-in = [ "work" ];
      env.TOKEN.file = "~/.secrets/token";
      # Not a path, so nobody expects that something replaces this.
      env.PROMPT = "$(pwd) $ ";
    };
    profiles.open-source = {
      inherits = "claude";
      state = ":repo";
      # Not a secret either
      global-instructions = ./check-home-module.nix;
    };
    project-groups.work = [ "~/dev/work" ];
    mounts.notes.path = "~/notes";
    ports.web.port = 3000;
    dialogs.delay = 1.5;
    cargo.enable = true;
    paste.allow = [ "~/Downloads" ];
    editor = {
      command = "code --wait";
      replace = [ "vim" ];
    };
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
      open-source = base.profiles.open-source // {
        global-instructions = "${./check-home-module.nix}";
      };
    };
    project-groups.work = [
      "~/dev/client"
      "~/dev/work"
    ];
    mounts.notes = false;
    inherit (base)
      cargo
      default-profile
      dialogs
      editor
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
assert (home [ base ]).home.packages == [ hotdesk ];
assert (home [ ]).xdg.configFile == { };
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
assert worksFor "claude" "claude-code";
assert worksFor "antigravity" "antigravity-cli";
assert hasNoLinuxVersion (claude-code.override { ripgrep = mac.hello; });
assert hasNoLinuxVersion
  (packagesFor "aarch64-darwin" [ (_: old: { ripgrep = old.hello; }) ]).claude-code;
# This is another agent, so hotdesk downloads the right one.
assert withOldName.programs.hotdesk.antigravity.package == null;
assert withOldName.xdg.configFile == { };
pkgs.runCommandLocal "hotdesk-home-module"
  {
    nativeBuildInputs = [ pkgs.python3 ];
    expected = builtins.toJSON expected;
    both = builtins.toJSON expectedOfBoth;
    passAsFile = [
      "expected"
      "both"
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
    compare ${fileOf both} "$bothPath"
    grep 'unknown field `memori`' ${mistake}/testBuildFailure.log
    touch $out
  ''
