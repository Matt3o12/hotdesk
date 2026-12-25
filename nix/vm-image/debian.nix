# A plain Debian as a tar archive, installed from pinned packages without a VM.
#
# After changing `date` or `names`, generate the list of packages again:
#
#   nix build .#packages.aarch64-linux.vm-image.packageList
#   install -m 644 result nix/vm-image/packages.nix
#
# A new date also needs the new hash of the package index.
{
  lib,
  dpkg,
  fakeroot,
  fetchurl,
  runCommand,
  util-linux,
  vmTools,
}:

let
  date = "20261006T082722Z";
  archive = "https://snapshot.debian.org/archive";
  main = "${archive}/debian/${date}";

  index = fetchurl {
    url = "${main}/dists/trixie/main/binary-arm64/Packages.xz";
    hash = "sha256-vhazey90DwZuqT011W8E+U1jaT5aPrQhsFK/hvrnW80=";
  };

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
    "bzip2"
    "curl"
    "file"
    "git"
    "jq"
    "less"
    "ncurses-term"
    "patch"
    "ripgrep"
    "unzip"
    "vim-tiny"
    "xz-utils"
    "zip"
    "zstd"
  ];

  packageList = vmTools.debClosureGenerator {
    name = "debian-packages";
    packagesLists = [ index ];
    urlPrefix = main;
    packages = names;
  };

  packages =
    # The generated file starts with the date and names it was made for.
    assert lib.assertMsg (
      lib.hasInfix ": ${toString names}\n" (builtins.readFile ./packages.nix)
      && lib.hasInfix "/${date}/" (builtins.readFile ./packages.nix)
    ) "nix/vm-image/packages.nix is out of date, see nix/vm-image/debian.nix";
    lib.flatten (import ./packages.nix { inherit fetchurl; });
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
