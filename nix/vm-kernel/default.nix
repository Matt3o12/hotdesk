# The kernel of the VMs: everything built in, no modules. We choose its options in common.config and in
# a file for each processor architecture; the version, source and other patches come from nixpkgs.
#
# To see all options that result, build `vm-kernel.configfile`. The result of the kernel itself is the
# file `target` in $out.
{
  lib,
  stdenv,
  linuxKernel,
  linuxManualConfig,
}:

let
  upstream = linuxKernel.kernels.linux_6_18;
  inherit (stdenv.hostPlatform) isx86_64;

  # Lets Linux add its defaults for all other options. It would only drop an option that it does not
  # know or that needs another one, so this fails unless each line of ours is in the result.
  configfile = stdenv.mkDerivation {
    pname = "vm-kernel-config";
    inherit (kernel)
      version
      src
      patches
      postPatch
      depsBuildBuild
      nativeBuildInputs
      ;
    __structuredAttrs = true;
    makeFlags = kernel.commonMakeFlags;
    dontConfigure = true;
    buildPhase = ''
      cat ${./common.config} ${if isx86_64 then ./x86_64.config else ./arm64.config} > ours
      cp ours .config
      make "''${makeFlags[@]}" olddefconfig
      if grep -E '^(# )?CONFIG_' ours | grep -vxFf .config; then
        echo "The kernel does not have the options above as our files set them."
        exit 1
      fi
    '';
    installPhase = "cp .config $out";
  };

  kernel = linuxManualConfig {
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
  };
in
kernel.overrideAttrs (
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
