{
  lib,
  stdenv,
  rustPlatform,
  e2fsprogs,
  jq,
}:

let
  workspace = (lib.importTOML ../Cargo.toml).workspace.package;
  manifest = (lib.importTOML ../crates/hotdesk/Cargo.toml).package;
in
rustPlatform.buildRustPackage {
  pname = manifest.name;
  inherit (workspace) version;

  # Only what the build needs, so that editing a spec does not rebuild the command.
  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../clippy.toml
      ../crates
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;

  # Only the programs are built, but the tests of all crates run.
  cargoBuildFlags = [
    "--package=hotdesk"
    "--package=hotdesk-connect"
  ]
  ++ lib.optional stdenv.hostPlatform.isLinux "--package=hotdesk-cloud-hypervisor";
  cargoTestFlags = [ "--workspace" ];
  nativeCheckInputs = [
    # Creates disks. The finished command gets it with the other tools.
    e2fsprogs
    # For a script that runs in the VM, which has it as well.
    jq
  ];

  meta = {
    inherit (manifest) description;
    homepage = workspace.repository;
    license = lib.licenses.mit;
    mainProgram = "hotdesk";
  };
}
