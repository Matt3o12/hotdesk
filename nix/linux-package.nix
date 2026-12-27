# Finds the Linux version of a package of the host, however it got into the user's configuration: it is in the same
# nixpkgs. Nobody has to name that, because each package knows the file that describes it.
#
# This never guesses. The nixpkgs has to contain exactly the given package, or the user has changed something that would
# be missing in the Linux version. `fail` gets the reason then.
{
  lib,
  # The system of the VM
  guest,
  fail,
}:
package:

let
  host = package.stdenv.hostPlatform.system or package.system or null;
  name = lib.getName package;

  # Looks like "/nix/store/…-source/pkgs/by-name/…/package.nix:12".
  position = package.meta.position or "";
  parts = builtins.match "(.*)/pkgs/.*" position;
  nixpkgs = lib.head parts;
  isInNixpkgs = parts != null && builtins.pathExists (nixpkgs + "/pkgs/top-level/all-packages.nix");

  packageFor =
    system:
    (import nixpkgs {
      inherit system;
      overlays = [ ];
      config.allowUnfree = true;
    }).${name} or null;
  again = packageFor host;
in
if host == guest then
  package
else if host == null then
  fail "it does not say for which system it is"
else if !isInNixpkgs then
  fail "it is not described in nixpkgs"
else if again == null then
  fail "its nixpkgs has no package with the name '${name}'"
else if again.drvPath != package.drvPath then
  fail "it differs from '${name}' in its nixpkgs, for example because of an override or an overlay"
else
  packageFor guest
