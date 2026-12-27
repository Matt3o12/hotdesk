# What a server of Claude's vendor contains, for the end-to-end tests: the real Claude for VMs, and small programs that
# stand in for other versions. A key that only exists here has signed them.
{
  lib,
  runCommandLocal,
  gnupg,
  jq,
  zstd,
  # The package for VMs, of which only the file from the vendor is used
  claude-code,
}:

let
  platform = if claude-code.stdenv.hostPlatform.isAarch64 then "linux-arm64" else "linux-x64";
in
runCommandLocal "hotdesk-e2e-claude-server"
  {
    nativeBuildInputs = [
      gnupg
      jq
      zstd
    ];
  }
  ''
    # The path of a socket must not be too long.
    export GNUPGHOME=$(mktemp -d /tmp/gpg.XXXX)
    gpg --batch --quiet --passphrase "" --quick-gen-key "hotdesk tests" ed25519 sign never

    # $1: a version, $2: the packed program
    publish() {
      folder=$out/site/$1
      mkdir -p $folder/${platform}
      ln -s "$2" $folder/${platform}/claude.zst
      jq -n --arg version "$1" --arg checksum "$(sha256sum < "$2" | cut -d " " -f 1)" \
        --argjson size "$(stat -L -c %s "$2")" \
        '{ $version, platforms: { "${platform}": { binary: "claude.zst", $checksum, $size } } }' \
        > $folder/manifest.zst.json
      gpg --batch --quiet --armor --detach-sign --output $folder/manifest.zst.json.sig $folder/manifest.zst.json
    }

    mkdir -p $out/small
    # $1: a version
    publish_small() {
      printf '#!/bin/sh\necho "small %s" "$@"\n' "$1" > program
      zstd -q program -o $out/small/$1
      publish $1 $out/small/$1
    }

    publish ${claude-code.version} ${claude-code.src}
    for channel in latest stable; do
      echo ${claude-code.version} > $out/site/$channel
    done
    for version in 1.0.0 1.0.1 1.0.2 1.0.3; do
      publish_small $version
    done
    # Signed, but not this
    cp -f $out/site/1.0.0/manifest.zst.json.sig $out/site/1.0.2/
    # Not what was signed, but as long as that
    size=$(stat -L -c %s $out/site/1.0.3/${platform}/claude.zst)
    rm $out/site/1.0.3/${platform}/claude.zst
    head -c "$size" /dev/zero > $out/site/1.0.3/${platform}/claude.zst

    gpg --batch --armor --export > $out/key.asc
    gpgconf --kill all
    rm -r $GNUPGHOME
  ''
