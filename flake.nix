{
  description = "Start a coding agent in a disposable Linux VM";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;

      # Hosts that can run the command.
      hosts = [ "aarch64-darwin" ];
      # Systems with checks and a development shell. This includes those of CI runners.
      systems = hosts ++ [
        "aarch64-linux"
        "x86_64-linux"
      ];

      forSystems = names: f: lib.genAttrs names (system: f nixpkgs.legacyPackages.${system});

      # The VM's kernel and system. Macs need a Linux builder or a cache for them.
      vmPackages =
        system:
        let
          pkgs = import nixpkgs {
            inherit system;
            # The agent is the only unfree package.
            config.allowUnfreePredicate = package: lib.getName package == "claude-code";
          };
        in
        {
          vm-kernel = pkgs.callPackage ./nix/vm-kernel { };
          vm-image = pkgs.callPackage ./nix/vm-image { };
        };

      hotdesk = pkgs: pkgs.callPackage ./nix/package.nix { };
      formatter = pkgs: pkgs.callPackage ./nix/formatter.nix { };
    in
    {
      packages =
        forSystems hosts (pkgs: {
          default = hotdesk pkgs;
        })
        // lib.genAttrs [ "aarch64-linux" ] vmPackages;

      formatter = forSystems systems formatter;

      checks = forSystems systems (
        pkgs:
        import ./nix/checks.nix {
          inherit pkgs;
          src = self;
          hotdesk = hotdesk pkgs;
          formatter = formatter pkgs;
        }
      );

      devShells = forSystems systems (pkgs: {
        default = pkgs.mkShell {
          packages = [
            pkgs.cargo
            pkgs.clippy
            pkgs.rust-analyzer
            pkgs.rustc
            pkgs.rustfmt
            (formatter pkgs)
            pkgs.e2fsprogs
            pkgs.jq
          ]
          ++ lib.optional pkgs.stdenv.hostPlatform.isDarwin pkgs.vfkit;

          env.RUST_SRC_PATH = pkgs.rustPlatform.rustLibSrc;
        };
      });
    };
}
