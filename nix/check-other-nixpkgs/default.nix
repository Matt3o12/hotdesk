# A stand-in for another version of nixpkgs, as far as `linux-package.nix` needs it. Nothing in it can be built.
{
  system,
  config,
  overlays,
}:

let
  package =
    pname:
    derivation {
      inherit system pname;
      name = "${pname}-0.0.1";
      builder = "none";
    }
    // {
      inherit pname;
      stdenv.hostPlatform = { inherit system; };
      meta.position = "${toString ./.}/pkgs/by-name/${pname}.nix:1";
    };
in
assert config.allowUnfree && overlays == [ ];
{
  claude-code = package "claude-code";
  antigravity-cli = package "antigravity-cli";
}
