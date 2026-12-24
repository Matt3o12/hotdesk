{
  treefmt,
  nixfmt,
  prettier,
  rustfmt,
  taplo,
}:

treefmt.withConfig {
  runtimeInputs = [
    nixfmt
    prettier
    rustfmt
    taplo
  ];

  settings = {
    tree-root-file = "flake.nix";
    on-unmatched = "info";

    formatter = {
      nix = {
        command = "nixfmt";
        includes = [ "*.nix" ];
      };
      rust = {
        command = "rustfmt";
        options = [
          "--edition"
          "2024"
        ];
        includes = [ "*.rs" ];
      };
      toml = {
        command = "taplo";
        options = [ "format" ];
        includes = [ "*.toml" ];
      };
      markdown = {
        command = "prettier";
        options = [ "--write" ];
        includes = [ "*.md" ];
      };
    };
  };
}
