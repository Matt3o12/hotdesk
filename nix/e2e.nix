# The end-to-end tests, for the machine of a developer. They start VMs, which neither a Nix
# build nor a hosted CI runner can do.
{
  lib,
  writeShellApplication,
  python3,
  hotdesk,
  vm-image,
}:

writeShellApplication {
  name = "hotdesk-e2e";
  runtimeInputs = [ (python3.withPackages (packages: [ packages.pyte ])) ];
  text = ''
    export HOTDESK=${lib.getExe hotdesk} HOTDESK_E2E_IMAGE=${vm-image}
    exec python3 ${../tests/e2e.py} "$@"
  '';
}
