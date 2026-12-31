# Updates what this flake pins: nixpkgs and the date of the Debian packages. Runs in a checkout of hotdesk, on any
# system, and needs no Linux builder.
{
  lib,
  callPackage,
  writeShellApplication,
  cacert,
  curl,
  debian-archive-keyring,
  python3,
  sequoia-sqv,
  # The packages of nixpkgs for VMs, and those for a host with Linux
  guestPkgs,
  linuxPkgs,
}:

let
  listFor = guest: (callPackage ./vm-image/debian.nix { inherit guest; }).packageList;

  # nixpkgs does not say which changes fix a security hole. A fix is a newer version or another patch.
  describe = package: {
    inherit (package) version;
    patches = map (patch: patch.name or (baseNameOf patch)) (package.patches or [ ]);
  };
in
writeShellApplication {
  name = "hotdesk-update";
  runtimeInputs = [
    curl
    python3
    sequoia-sqv
  ];
  text = ''
    export SSL_CERT_FILE=''${SSL_CERT_FILE:-${cacert}/etc/ssl/certs/ca-bundle.crt}
    exec python3 ${./update.py} ${debian-archive-keyring}/share/keyrings/debian-archive-keyring.pgp "$@"
  '';

  passthru = {
    packageLists = {
      amd64 = listFor "x86_64-linux";
      arm64 = listFor "aarch64-linux";
    };
    # What separates a VM from the computer, and websites and containers from the VM. An update of these does not wait.
    urgent = {
      kernel = describe (guestPkgs.callPackage ./vm-kernel { });
      cloud-hypervisor = describe linuxPkgs.cloud-hypervisor;
      virtiofsd = describe linuxPkgs.virtiofsd;
    };
  };
}
