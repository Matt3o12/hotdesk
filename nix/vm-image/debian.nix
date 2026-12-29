# A plain Debian as a tar archive, installed from pinned packages without a VM.
#
# After changing `date` or `names`, generate the lists of packages again:
#
#   nix build .#packages.aarch64-linux.vm-image.packageList
#   install -m 644 result nix/vm-image/packages.nix
#   nix build .#packages.x86_64-linux.vm-image.packageList
#   install -m 644 result nix/vm-image/packages-amd64.nix
#
# A new date also needs the new hashes of the package indexes.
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
}:

let
  date = "20261225T143819Z";
  archive = "https://snapshot.debian.org/archive";

  # What differs between the architectures
  inherit
    (
      {
        aarch64-linux = {
          architecture = "arm64";
          releaseHash = "sha256-W5oBDmcw5AGekPy4HJKtWfBhlViQ1pG30RFjfT+NPas=";
          securityHash = "sha256-BpDur/GZYNxqXiGx6Dqrv3zNXkNIO64o5S/dmWODjGk=";
          list = ./packages.nix;
        };
        x86_64-linux = {
          architecture = "amd64";
          releaseHash = "sha256-vj19lqBA7aBQXBgIzMxn8YO7wF3/CELFD4jmw5ZVdBI=";
          securityHash = "sha256-cOgjak1YBWkl9Q4ZD+KE90DIZhlNxAKlr1mRFrgL298=";
          list = ./packages-amd64.nix;
        };
      }
      .${stdenv.hostPlatform.system}
    )
    architecture
    releaseHash
    securityHash
    list
    ;

  release = fetchurl {
    url = "${archive}/debian/${date}/dists/trixie/main/binary-${architecture}/Packages.xz";
    hash = releaseHash;
  };
  security = fetchurl {
    url = "${archive}/debian-security/${date}/dists/trixie-security/main/binary-${architecture}/Packages.xz";
    hash = securityHash;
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
