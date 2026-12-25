{
  treefmt,
  nixfmt,
  prettier,
  ruff,
  rustfmt,
  taplo,
}:

treefmt.withConfig {
  runtimeInputs = [
    nixfmt
    prettier
    ruff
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
      python = {
        command = "ruff";
        options = [
          "format"
          "--no-cache"
        ];
        includes = [ "*.py" ];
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
