# The kernel of the VMs: everything built in, no modules. Its configuration is ours; the
# version, source and other patches come from nixpkgs.
#
# A new kernel series needs a new configuration: run `make olddefconfig` in its source with
# the old one, and check what changed. The result is $out/Image.
{
  lib,
  linuxKernel,
  linuxManualConfig,
}:

let
  upstream = linuxKernel.kernels.linux_6_18;
in
# The VM lets everyone in who connects over vsock, because only the host can. With loopback,
# every program in the VM could too.
assert lib.assertMsg (lib.hasInfix "\n# CONFIG_VSOCKETS_LOOPBACK is not set\n" (
  builtins.readFile ./config
)) "nix/vm-kernel/config must not turn on VSOCKETS_LOOPBACK";
(linuxManualConfig {
  inherit (upstream)
    version
    modDirVersion
    src
    ;
  kernelPatches = upstream.kernelPatches ++ [
    {
      name = "few-vmids";
      patch = ./few-vmids.patch;
    }
  ];
  configfile = ./config;
}).overrideAttrs
  {
    # With so few options, any builder will do: a fast one needs about a minute, and one with two small
    # ARM cores about 20.
    requiredSystemFeatures = [ ];
  }
