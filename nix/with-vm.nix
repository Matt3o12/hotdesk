# The command together with what it needs to start VMs. The variables are only defaults, so
# users can replace each part.
{
  lib,
  stdenv,
  runCommand,
  makeBinaryWrapper,
  linkFarm,
  e2fsprogs,
  gitMinimal,
  openssh,
  cloud-hypervisor,
  virtiofsd,
  # Only used on macOS
  vfkit,
  hotdesk,
  vm-image,
  vm-kernel,
}:

let
  # Not added to PATH, so that programs which hotdesk starts for the user do not see them.
  tools = linkFarm "hotdesk-tools" (
    {
      # Reads the user's configuration.
      git = lib.getExe gitMinimal;
      hotdesk-connect = lib.getExe' hotdesk "hotdesk-connect";
      mke2fs = lib.getExe' e2fsprogs "mke2fs";
      resize2fs = lib.getExe' e2fsprogs "resize2fs";
      ssh = lib.getExe' openssh "ssh";
    }
    // (
      if stdenv.hostPlatform.isDarwin then
        {
          hotdesk-clipboard = lib.getExe' hotdesk "hotdesk-clipboard";
          vfkit = lib.getExe vfkit;
        }
      else
        {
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
      --set-default HOTDESK_KERNEL ${vm-kernel}/Image \
      --set-default HOTDESK_IMAGE ${vm-image} \
      --set-default HOTDESK_TOOLS ${tools}
    ln -s ${hotdesk}/share $out/share
  ''
