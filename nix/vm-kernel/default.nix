# The kernel of the VMs: everything built in, no modules. Its configurations are ours, one for
# each processor architecture; the version, source and other patches come from nixpkgs.
#
# A new kernel series needs new configurations: run `make olddefconfig` in its source with
# the old ones, and check what changed. The result is the file `target` in $out.
{
  lib,
  stdenv,
  linuxKernel,
  linuxManualConfig,
}:

let
  upstream = linuxKernel.kernels.linux_6_18;
  inherit (stdenv.hostPlatform) isx86_64;
  configfile = if isx86_64 then ./config-x86_64 else ./config;
in
# The VM lets everyone in who connects over vsock, because only the host can. With loopback,
# every program in the VM could too.
assert lib.assertMsg (lib.hasInfix "\n# CONFIG_VSOCKETS_LOOPBACK is not set\n" (
  builtins.readFile configfile
)) "${toString configfile} must not turn on VSOCKETS_LOOPBACK";
(linuxManualConfig {
  inherit configfile;
  inherit (upstream)
    version
    modDirVersion
    src
    ;
  kernelPatches =
    upstream.kernelPatches
    # Only Macs need it.
    ++ lib.optional (!isx86_64) {
      name = "few-vmids";
      patch = ./few-vmids.patch;
    };
  # Cloud Hypervisor starts either of them directly, without a boot loader or decompression.
  target = if isx86_64 then "vmlinux" else "Image";
}).overrideAttrs
  (
    old:
    {
      # With so few options, any builder will do: a fast one needs about a minute, and one with two small
      # ARM cores about 20.
      requiredSystemFeatures = [ ];
    }
    // lib.optionalAttrs isx86_64 {
      # Linux would install the compressed kernel, which was not built.
      installFlags = old.installFlags ++ [ "KBUILD_IMAGE=vmlinux" ];
    }
  )
