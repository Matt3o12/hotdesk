# A stand-in for another version of nixpkgs, as far as `linux-package.nix` needs it. Nothing in it can be built.
{
  system,
  config,
  overlays,
}:

assert config.allowUnfree && overlays == [ ];
{
  claude-code =
    derivation {
      inherit system;
      name = "claude-code-0.0.1";
      pname = "claude-code";
      builder = "none";
    }
    // {
      pname = "claude-code";
      stdenv.hostPlatform = { inherit system; };
      meta.position = "${toString ./.}/pkgs/by-name/claude-code.nix:1";
    };
}
