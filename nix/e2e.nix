# The end-to-end tests, for the machine of a developer. They start VMs, which neither a Nix
# build nor a hosted CI runner can do.
{
  lib,
  pkgs,
  stdenv,
  writeShellApplication,
  gitMinimal,
  gnupg,
  procps,
  e2fsprogs,
  runCommand,
  hotdesk,
  # Python with the libraries that the tests need
  python,
  vm-image,
  # The packages of nixpkgs for VMs
  guestPkgs,
  callPackage,
}:

let
  # Files for Claude as people have them who manage them with Nix: links from one package to another
  files = runCommand "hotdesk-e2e-claude" { } ''
    mkdir -p $out/skills
    echo 'memory from the store' > $out/CLAUDE.md
    ln -s ${skill} $out/skills/from-the-store
    printf '#!%s\necho "status line from the store"\n' "$SHELL" > $out/status
    chmod +x $out/status
    cat > $out/settings.json <<EOF
    {
      "statusLine": { "type": "command", "command": "$out/status --short" },
      "hooks": {
        "UserPromptSubmit": [
          { "hooks": [{ "type": "command", "command": "$out/status" }] },
          { "hooks": [{ "type": "command", "command": "osascript -e beep" }] }
        ]
      }
    }
    EOF
  '';
  skill = runCommand "hotdesk-e2e-skill" { } ''
    mkdir -p $out/scripts
    printf -- '---\nname: from-the-store\ndescription: a skill from the store\n---\n' > $out/SKILL.md
    printf '#!%s\necho "skill runs"\n' "$SHELL" > $out/scripts/run
    chmod +x $out/scripts/run
  '';
  # The same for Antigravity
  antigravityFiles = runCommand "hotdesk-e2e-antigravity" { } ''
    mkdir -p $out/skills
    echo 'a rule from the store' > $out/AGENTS.md
    echo '{ "modelProvider": "gemini" }' > $out/settings.json
    ln -s ${skill} $out/skills/from-the-store
  '';
  server = callPackage ./e2e-claude-server.nix { inherit (guestPkgs) claude-code; };

  # Stand-ins for a package with an agent. They depend on something that neither the image nor the host has.
  agents = {
    package = agent guestPkgs;
    # Does not run in a VM of a Mac
    ofHost = agent pkgs;
  };
  agent =
    pkgs:
    let
      dependency = pkgs.runCommandLocal "hotdesk-e2e-dependency" { } "echo 'from a package' > $out";
    in
    pkgs.runCommandLocal "claude-code-0.1.0" { } ''
      mkdir -p $out/bin
      ln -s ${pkgs.hello}/bin/hello $out/bin/other
      # A test can say what it does instead.
      printf '#!%s\n[ ! -e agent.sh ] || . ./agent.sh\ncat ${dependency}; ${pkgs.hello}/bin/hello "$@"\n' \
        ${pkgs.runtimeShell} > $out/bin/claude
      chmod +x $out/bin/claude
      ln -s claude $out/bin/agy
    '';
in
writeShellApplication {
  name = "hotdesk-e2e";
  runtimeInputs = [
    python
    gitMinimal
    gnupg
    # To change a copy of the image
    e2fsprogs
  ]
  ++ lib.optional stdenv.hostPlatform.isLinux procps;
  text = ''
    export HOTDESK=${lib.getExe hotdesk} HOTDESK_E2E_IMAGE=${vm-image}
    export HOTDESK_E2E_TOOLS=${hotdesk.tools} HOTDESK_E2E_CLAUDE=${files}
    export HOTDESK_E2E_CLAUDE_SERVER=${server}
    export HOTDESK_E2E_ANTIGRAVITY=${guestPkgs.antigravity-cli.src}
    export HOTDESK_E2E_ANTIGRAVITY_VERSION=${guestPkgs.antigravity-cli.version}
    export HOTDESK_E2E_ANTIGRAVITY_FILES=${antigravityFiles}
    export HOTDESK_E2E_PACKAGE=${agents.package} HOTDESK_E2E_PACKAGE_OF_HOST=${agents.ofHost}
    exec python3 ${../tests}/run_e2e.py "$@"
  '';
}
