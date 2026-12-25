# The end-to-end tests, for the machine of a developer. They start VMs, which neither a Nix
# build nor a hosted CI runner can do.
{
  lib,
  writeShellApplication,
  gitMinimal,
  python3,
  vfkit,
  hotdesk,
  vm-image,
}:

writeShellApplication {
  name = "hotdesk-e2e";
  runtimeInputs = [
    (python3.withPackages (packages: [ packages.pyte ]))
    gitMinimal
  ];
  text = ''
    export HOTDESK=${lib.getExe hotdesk} HOTDESK_E2E_IMAGE=${vm-image}
    # The vfkit without hotdesk's patches
    export HOTDESK_E2E_TOOLS=${hotdesk.tools} HOTDESK_E2E_PLAIN_VFKIT=${lib.getExe vfkit}
    exec python3 ${../tests/e2e.py} "$@"
  '';
}
