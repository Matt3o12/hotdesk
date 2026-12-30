# The command together with what it needs to start VMs. Users can replace each part with a variable. Their own image has
# another one, because hotdesk only updates its own.
{
  lib,
  stdenv,
  runCommand,
  makeBinaryWrapper,
  linkFarm,
  curl,
  e2fsprogs,
  gitMinimal,
  openssh,
  sequoia-sqv,
  zstd,
  cloud-hypervisor,
  virtiofsd,
  hotdesk,
  vm-image,
  vm-kernel,
  # When this version was made, as in `lastModifiedDate` of a flake. It is not a part of the command itself, which would
  # otherwise have to be built again for each commit.
  date ? null,
}:

let
  # Not added to PATH, so that programs which hotdesk starts for the user do not see them.
  tools = linkFarm "hotdesk-tools" (
    {
      # Reads the user's configuration.
      git = lib.getExe gitMinimal;
      hotdesk-connect = lib.getExe' hotdesk "hotdesk-connect";
      hotdesk-update-agent = lib.getExe' hotdesk "hotdesk-update-agent";
      hotdesk-update-system = lib.getExe' hotdesk "hotdesk-update-system";
      mke2fs = lib.getExe' e2fsprogs "mke2fs";
      resize2fs = lib.getExe' e2fsprogs "resize2fs";
      # Checks signatures, and can do nothing else.
      sqv = lib.getExe' sequoia-sqv "sqv";
      ssh = lib.getExe' openssh "ssh";
      zstd = lib.getExe' zstd "zstd";
    }
    // (
      if stdenv.hostPlatform.isDarwin then
        {
          # It trusts the certificates in the Keychain, such as those of a company's proxy.
          curl = "/usr/bin/curl";
          hotdesk-clipboard = lib.getExe' hotdesk "hotdesk-clipboard";
          hotdesk-mac-vm = lib.getExe' hotdesk "hotdesk-mac-vm";
        }
      else
        {
          curl = lib.getExe' curl "curl";
          cloud-hypervisor = lib.getExe' cloud-hypervisor "cloud-hypervisor";
          hotdesk-start-vm = lib.getExe' hotdesk "hotdesk-start-vm";
          virtiofsd = lib.getExe' virtiofsd "virtiofsd";
        }
    )
  );
in
runCommand hotdesk.name
  {
    nativeBuildInputs = [ makeBinaryWrapper ];
    inherit (hotdesk) meta version;
    passthru = { inherit tools; };
    pname = "hotdesk";
  }
  ''
    makeWrapper ${lib.getExe hotdesk} $out/bin/hotdesk \
      --set-default HOTDESK_KERNEL ${vm-kernel}/${vm-kernel.target} \
      --set HOTDESK_SHIPPED_IMAGE ${vm-image} \
      ${lib.optionalString (date != null) "--set-default HOTDESK_DATE ${date}"} \
      --set-default HOTDESK_TOOLS ${tools}
    ln -s ${hotdesk}/share $out/share
  ''
