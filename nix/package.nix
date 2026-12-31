{
  lib,
  stdenv,
  rustPlatform,
  # Only used on macOS
  darwin,
  e2fsprogs,
  gitMinimal,
  installShellFiles,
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
      (lib.fileset.difference ../crates ../crates/README.md)
    ];
  };

  cargoLock.lockFile = ../Cargo.lock;

  # Only the programs are built, but the tests of all crates run.
  cargoBuildFlags = [
    "--package=hotdesk"
    "--package=hotdesk-update-agent"
    "--package=hotdesk-update-system"
    "--package=hotdesk-connect"
  ]
  ++ lib.optional stdenv.hostPlatform.isLinux "--package=hotdesk-cloud-hypervisor"
  ++ lib.optionals stdenv.hostPlatform.isDarwin [
    "--package=hotdesk-clipboard"
    "--package=hotdesk-mac-vm"
  ];
  cargoTestFlags = [ "--workspace" ];
  nativeBuildInputs = [
    installShellFiles
  ]
  ++ lib.optional stdenv.hostPlatform.isDarwin darwin.sigtool;
  nativeCheckInputs = [
    # Creates disks. The finished command gets it with the other tools.
    e2fsprogs
    # Also one of the other tools. The tests need to know how it names files.
    gitMinimal
    # For a script that runs in the VM, which has it as well.
    jq
  ];

  # The scripts only ask hotdesk, so they fit every configuration. zsh loads its script when somebody completes
  # for the first time, and would only define a function then. Bash needs help with a colon.
  postInstall = lib.optionalString (stdenv.buildPlatform.canExecute stdenv.hostPlatform) ''
    for shell in bash fish zsh; do
      HOTDESK_COMPLETE=$shell $out/bin/hotdesk > hotdesk.$shell
    done
    echo '[[ $funcstack[1] != _hotdesk ]] || _clap_dynamic_completer_hotdesk "$@"' >> hotdesk.zsh
    cat ${./completion.bash} >> hotdesk.bash
    installShellCompletion hotdesk.{bash,fish,zsh}
  '';

  # macOS only lets programs run VMs that say so in their signature. Nobody needs a certificate for that. This comes after
  # everything that changes the program.
  postFixup = lib.optionalString stdenv.hostPlatform.isDarwin ''
    codesign --entitlements ${../crates/hotdesk-mac-vm/entitlements.plist} -f -s - $out/bin/hotdesk-mac-vm
  '';

  meta = {
    inherit (manifest) description;
    homepage = workspace.repository;
    license = lib.licenses.mit;
    mainProgram = "hotdesk";
  };
}
