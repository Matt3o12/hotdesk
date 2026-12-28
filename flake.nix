{
  description = "Start a coding agent in a disposable Linux VM";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;

      # Hosts that can run the command, and the system of their VMs.
      guests = {
        aarch64-darwin = "aarch64-linux";
        aarch64-linux = "aarch64-linux";
      };
      hosts = lib.attrNames guests;
      # Systems with checks and a development shell. This includes those of CI runners.
      systems = hosts ++ [ "x86_64-linux" ];

      forSystems = names: f: lib.genAttrs names (system: f nixpkgs.legacyPackages.${system});

      # The VM's kernel and system. Macs need a Linux builder or a cache for them.
      vmPackages =
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          vm-kernel = pkgs.callPackage ./nix/vm-kernel { };
          vm-image = pkgs.callPackage ./nix/vm-image { inherit nixpkgs; };
        };

      # The command alone. It can be built and tested without the VM's kernel and image.
      hotdesk = pkgs: pkgs.callPackage ./nix/package.nix { };
      formatter = pkgs: pkgs.callPackage ./nix/formatter.nix { };
      # Everything has to use this one instead of the one from nixpkgs, which cannot share folders
      # read-only.
      vfkit = pkgs: pkgs.callPackage ./nix/vfkit { };
      # With the libraries of the tests
      python = pkgs: pkgs.python3.withPackages (packages: [ packages.pyte ]);
    in
    {
      packages = lib.recursiveUpdate (forSystems hosts (
        pkgs:
        let
          inherit (pkgs.stdenv.hostPlatform) system;
          inherit (self.packages.${guests.${system}}) vm-image vm-kernel;
        in
        {
          default = pkgs.callPackage ./nix/with-vm.nix {
            hotdesk = hotdesk pkgs;
            vfkit = vfkit pkgs;
            inherit vm-image vm-kernel;
          };
          e2e = pkgs.callPackage ./nix/e2e.nix {
            hotdesk = self.packages.${system}.default;
            python = python pkgs;
            inherit vm-image;
            guestPkgs = import nixpkgs {
              system = guests.${system};
              # The tests run the real ones. Nothing else in this flake is unfree.
              config.allowUnfreePredicate =
                package:
                lib.elem (lib.getName package) [
                  "antigravity-cli"
                  "claude-code"
                ];
            };
          };
        }
      )) (lib.genAttrs (lib.attrValues guests) vmPackages);

      homeModules.default = import ./nix/home-module.nix self;

      formatter = forSystems systems formatter;

      checks = forSystems systems (
        pkgs:
        import ./nix/checks.nix {
          inherit pkgs;
          src = self;
          hotdesk = hotdesk pkgs;
          formatter = formatter pkgs;
          homeModule = self.homeModules.default;
          python = python pkgs;
        }
        // lib.optionalAttrs pkgs.stdenv.hostPlatform.isDarwin { vfkit = vfkit pkgs; }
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
            (python pkgs)
            pkgs.ruff
          ]
          ++ lib.optional pkgs.stdenv.hostPlatform.isDarwin (vfkit pkgs);

          env.RUST_SRC_PATH = pkgs.rustPlatform.rustLibSrc;
        };
      });
    };
}
