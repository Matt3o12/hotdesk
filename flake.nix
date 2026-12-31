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
        x86_64-linux = "x86_64-linux";
      };
      # Each of them also has checks and a development shell.
      hosts = lib.attrNames guests;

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
            inherit vm-image vm-kernel;
            # Files that are not committed could be from any time, however old the last commit is.
            date = if self ? rev then self.lastModifiedDate else null;
          };
          update = pkgs.callPackage ./nix/update.nix {
            guestPkgs = nixpkgs.legacyPackages.${guests.${system}};
            linuxPkgs = nixpkgs.legacyPackages.x86_64-linux;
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

      formatter = forSystems hosts formatter;

      checks = forSystems hosts (
        pkgs:
        import ./nix/checks.nix {
          inherit pkgs;
          src = self;
          hotdesk = hotdesk pkgs;
          formatter = formatter pkgs;
          homeModule = self.homeModules.default;
          python = python pkgs;
        }
      );

      devShells = forSystems hosts (pkgs: {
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
          ];

          env.RUST_SRC_PATH = pkgs.rustPlatform.rustLibSrc;
        };
      });
    };
}
