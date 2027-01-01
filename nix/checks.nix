{
  pkgs,
  src,
  hotdesk,
  formatter,
  homeModule,
  # Python with the libraries that the tests need
  python,
}:

let
  check =
    name: nativeBuildInputs: script:
    pkgs.runCommandLocal "hotdesk-${name}" { inherit nativeBuildInputs; } ''
      cd ${src}
      ${script}
      touch $out
    '';

  # Newer versions of Rust often warn about more, which must not hold back an update of nixpkgs. So the workflow for these
  # updates sets the variable. It is always empty without `--impure`.
  denied =
    if builtins.getEnv "HOTDESK_ALLOW_WARNINGS" == "" then
      "warnings"
    else
      # Mistakes rather than style. Our Cargo.toml makes them warnings, together with all others.
      "clippy::correctness";
in
{
  # Building the package also runs the unit tests.
  package = hotdesk;

  clippy = hotdesk.overrideAttrs (old: {
    pname = "${old.pname}-clippy";
    nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.clippy ];
    buildPhase = "cargo clippy --offline --workspace --all-targets -- --deny ${denied}";
    doCheck = false;
    installPhase = "touch $out";
    # There is no program to sign.
    postFixup = "";
  });

  # treefmt changes files in place and fails if there was something to change.
  formatting = check "formatting" [ formatter ] ''
    cp -r . "$TMPDIR/src"
    chmod -R u+w "$TMPDIR/src"
    cd "$TMPDIR/src"
    HOME=$TMPDIR treefmt --ci --walk filesystem
  '';

  shell = check "shell" [ pkgs.shellcheck ] ''
    shellcheck --shell=bash nix/vm-image/*.sh nix/vm-image/files/usr/lib/hotdesk/* \
      crates/*/src/*.sh
  '';

  python = check "python" [ pkgs.ruff ] ''
    ruff check --no-cache .github nix tests
  '';

  completion =
    check "completion"
      [
        hotdesk
        pkgs.bashInteractive
        pkgs.fish
        pkgs.python3
        pkgs.zsh
      ]
      ''
        python3 tests/completion.py ${hotdesk}/share
      '';

  configuration =
    check "configuration"
      [
        hotdesk
        pkgs.gitMinimal
        pkgs.procps
        python
      ]
      ''
        export HOME=$TMPDIR HOTDESK=${hotdesk}/bin/hotdesk
        # Only the tests with VMs need them.
        export HOTDESK_E2E_TOOLS=/missing HOTDESK_E2E_PACKAGE=/missing
        export HOTDESK_E2E_CLAUDE=/missing HOTDESK_E2E_CLAUDE_SERVER=/missing
        export HOTDESK_E2E_ANTIGRAVITY=/missing HOTDESK_E2E_ANTIGRAVITY_FILES=/missing
        python3 tests/configuration.py
      '';

  update = check "update" [ pkgs.gnupg pkgs.python3 pkgs.sequoia-sqv ] ''
    PYTHONPATH=nix python3 -B tests/update_tool.py
  '';

  update-rust = check "update-rust" [ pkgs.python3 ] ''
    python3 -B tests/update_rust.py
  '';

  workflows = check "workflows" [ pkgs.actionlint pkgs.shellcheck ] ''
    actionlint .github/workflows/*.yml
  '';

  # lychee does not start without certificates, even though it stays offline.
  links = check "links" [ pkgs.lychee ] ''
    export SSL_CERT_FILE=${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt
    lychee --offline --include-fragments --no-progress README.md crates/README.md specs docs
  '';

  # The map of the crates is only useful if it has all of them.
  crates = check "crates" [ ] ''
    for folder in crates/*/; do
      name=$(basename "$folder")
      grep -q "^| \`$name\` " crates/README.md || { echo "crates/README.md does not name $name"; exit 1; }
    done
  '';

  toml-examples = check "toml-examples" [ pkgs.python3 ] ''
    python3 ${./check-toml-examples.py} ${hotdesk}/bin/hotdesk specs
  '';

  home-module = import ./check-home-module.nix { inherit pkgs hotdesk homeModule; };
}
