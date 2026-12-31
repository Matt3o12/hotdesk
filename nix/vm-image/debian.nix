# A plain Debian as a tar archive, installed from pinned packages without a VM.
#
# `nix run .#update` moves it to a newer date. After changing `names`, generate the lists of packages again:
#
#   nix build .#update.packageLists.arm64
#   install -m 644 result nix/vm-image/packages.nix
#   nix build .#update.packageLists.amd64
#   install -m 644 result nix/vm-image/packages-amd64.nix
{
  lib,
  dpkg,
  fakeroot,
  fetchurl,
  perl,
  runCommand,
  stdenv,
  util-linux,
  vmTools,
  # The system of the VM. The lists of packages can be made on any other one.
  guest ? stdenv.hostPlatform.system,
}:

let
  # The date in Debian's archive, and the hashes of its package indexes then
  pinned = lib.importJSON ./debian-archive.json;
  inherit (pinned) date;
  archive = "https://snapshot.debian.org/archive";

  # What differs between the architectures
  inherit
    (
      {
        aarch64-linux = {
          architecture = "arm64";
          list = ./packages.nix;
        };
        x86_64-linux = {
          architecture = "amd64";
          list = ./packages-amd64.nix;
        };
      }
      .${guest}
    )
    architecture
    list
    ;

  release = fetchurl {
    url = "${archive}/debian/${date}/dists/trixie/main/binary-${architecture}/Packages.xz";
    hash = pinned.${architecture}.release;
  };
  security = fetchurl {
    url = "${archive}/debian-security/${date}/dists/trixie-security/main/binary-${architecture}/Packages.xz";
    hash = pinned.${architecture}.security;
  };
  index =
    runCommand "Packages.gz"
      {
        nativeBuildInputs = [
          dpkg
          perl
        ];
      }
      ''
        perl ${./newest-packages.pl} debian/${date} ${release} \
          debian-security/${date} ${security} | gzip -n > $out
      '';

  # Dependencies are added automatically, recommended packages are not.
  names = [
    # The packages every Debian has.
    "base-files"
    "base-passwd"
    "bash"
    "bsdutils"
    "coreutils"
    "dash"
    "debconf"
    "debianutils"
    "diffutils"
    "dpkg"
    "findutils"
    "grep"
    "gzip"
    "hostname"
    "init-system-helpers"
    "libc-bin"
    "login"
    "mount"
    "ncurses-base"
    "ncurses-bin"
    "perl-base"
    "sed"
    "sysvinit-utils"
    "tar"
    "util-linux"

    # The system and its connection to the host.
    "apt"
    "ca-certificates"
    "dbus"
    "fakeroot" # only for building the image
    "iproute2"
    "kmod"
    "openssh-server"
    "procps"
    "qemu-guest-agent"
    "socat"
    "sudo"
    "systemd"
    "systemd-sysv"
    "tzdata"
    "udev"
    "util-linux-extra" # hwclock, which the guest agent runs to set the clock

    # Tools that agents and people expect everywhere.
    "bash-completion"
    "bsdextrautils"
    "bzip2"
    "curl"
    "fd-find"
    "file"
    "gettext-base"
    "git"
    "git-lfs"
    "jq"
    "less"
    "lsof"
    "ncurses-term"
    "netcat-openbsd"
    "patch"
    "psmisc"
    "python3"
    "python3-venv"
    "ripgrep"
    "rsync"
    "sqlite3"
    "tree"
    "unzip"
    "vim-tiny"
    "wget"
    "xz-utils"
    "zip"
    "zstd"

    # Switched off until the extension [docker] asks for it, see build.sh.
    "docker.io"
    "docker-cli"
    "docker-buildx"
    "docker-compose"
  ];

  packageList = vmTools.debClosureGenerator {
    name = "debian-packages";
    packagesLists = [ index ];
    urlPrefix = archive;
    packages = names;
  };

  packages =
    # The generated file starts with the date and names it was made for.
    assert lib.assertMsg (
      lib.hasInfix ": ${toString names}\n" (builtins.readFile list)
      && lib.hasInfix "/${date}/" (builtins.readFile list)
    ) "${toString list} is out of date, see nix/vm-image/debian.nix";
    lib.flatten (import list { inherit fetchurl; });
in
runCommand "debian.tar"
  {
    nativeBuildInputs = [
      dpkg
      fakeroot
      util-linux
    ];
    # In the order in which they have to be installed.
    debs = map toString packages;
    passthru = { inherit archive date packageList; };
  }
  ''
    bash ${./install-debian.sh}
  ''
