# Our programs in the VM: the one that passes on connections between its programs and the host, and the
# editor. They are linked statically, so that the image needs nothing else for them.
#
# They become a part of the image, which is large. So this only depends on what matters for them: other
# crates and their dependencies can change without a new image.
{
  lib,
  glibc,
  rustPlatform,
  writeText,
}:

let
  crates = [
    "hotdesk-bridge"
    "hotdesk-chunks"
    "hotdesk-editor-request"
    "hotdesk-events"
    "hotdesk-notice"
    "hotdesk-vm-log"
    "hotdesk-wake"
  ];
  isOther = name: lib.hasPrefix "hotdesk-" name && !lib.elem name crates;

  # Without the lines for our other crates
  manifest = writeText "Cargo.toml" (
    lib.concatStringsSep "\n" (
      lib.filter (line: !isOther (lib.head (lib.splitString "." line))) (
        lib.splitString "\n" (lib.readFile ../../Cargo.toml)
      )
    )
  );

  # Each package is a paragraph. The first one is not about a package.
  paragraphs = lib.splitString "\n\n" (lib.trim (lib.readFile ../../Cargo.lock));
  packages = map (key: {
    inherit key;
    package = lib.head (fromTOML key).package;
  }) (lib.tail paragraphs);
  # Named with the version if there are several.
  find =
    name:
    lib.filter (
      { package, ... }: name == package.name || name == "${package.name} ${package.version}"
    ) packages;
  needed = lib.catAttrs "key" (
    lib.genericClosure {
      startSet = lib.concatMap find crates;
      operator = { package, ... }: lib.concatMap find (package.dependencies or [ ]);
    }
  );
  lock =
    lib.concatStringsSep "\n\n" (
      [ (lib.head paragraphs) ] ++ lib.filter (text: lib.elem text needed) paragraphs
    )
    + "\n";
in
rustPlatform.buildRustPackage {
  pname = "hotdesk-bridge";
  inherit ((lib.importTOML ../../Cargo.toml).workspace.package) version;

  src = lib.fileset.toSource {
    root = ../..;
    fileset = lib.fileset.unions (map (name: ../../crates + "/${name}") crates);
  };
  postUnpack = ''
    install -m 644 ${manifest} source/Cargo.toml
    install -m 644 ${writeText "Cargo.lock" lock} source/Cargo.lock
  '';
  cargoLock.lockFileContents = lock;

  # Not in buildInputs, because programs that run during the build are not static.
  env.RUSTFLAGS = "-C target-feature=+crt-static -L native=${glibc.static}/lib";
  stripAllList = [ "bin" ];
}
