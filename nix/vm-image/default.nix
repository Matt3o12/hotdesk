# The system inside the VM: Debian with Nix and what connects it to the host.
#
# The result is a folder with
#
#   root.img  an ext4 file system without partitions, for the first disk. It is almost full
#             and meant to be enlarged with resize2fs.
#   cmdline   the kernel command line that belongs to it
#   programs  the paths of all programs that are found through PATH, one per line
#   date      the day of its packages in Debian's archive, such as 20261225T143819Z
#
# What the host can rely on:
#
#   - The line @@HOTDESK-READY on the console (hvc0) means that it can connect to the SSH
#     server. The login itself waits until the basic system is up, usually a few
#     milliseconds later. If the line appears again, the VM was restarted.
#   - vsock port 22 is an SSH server. The users root and agent need no password or key.
#   - The VM connects to vsock port 1080 of the host, where a proxy has to accept HTTP CONNECT and
#     SOCKS5. Both sides send everything in chunks, see crates/hotdesk-chunks. Programs have a
#     network once the file /run/hotdesk/network exists.
#   - On vsock port 1081, the host can ask for a connection to a port of a program in the VM. The VM then
#     connects to port 1082 of the host, see crates/hotdesk-bridge/src/ports.rs.
#   - vsock port 1024 is a QEMU guest agent that can only set the clock. It starts after the
#     marker, and earlier connections are closed.
#   - An image in /tmp/.hotdesk-clipboard whose name ends with .png, .jpeg, .gif or .webp is what the user has just
#     pasted. The program wl-paste prints the newest one, and the host deletes them.
#   - /usr/lib/hotdesk/hotdesk-editor is an editor that opens the file on the host. For that, the variable
#     HOTDESK_EDITOR_SOCKET is the path of a Unix socket on which the host answers, see crates/hotdesk-editor-request.
#     Without it, the editor is vi. Started by another name through a link, it is the program with that name.
#   - Nix also reads /etc/nix/hotdesk.conf. With /usr/lib/hotdesk/build-done as its post-build-hook, what it builds is
#     saved in the background in /run/hotdesk/nix-builds, see /usr/lib/hotdesk/save-builds.
#   - Every folder in /nix/store has a mark that keeps an overlay on top of it from adding files to it. So whoever puts an
#     overlay with other packages there cannot change those of the image.
#   - Starting hotdesk-dev-shell.service registers the paths in the Nix store that /opt/hotdesk/dev-shell/registration
#     describes, except for those in /run/hotdesk/system-packages. The daemon of Nix waits for it.
#   - Starting hotdesk-package.service registers the paths in the Nix store that /opt/hotdesk/agent/registration
#     describes. The daemon of Nix waits for it.
#   - /etc/hotdesk/git/image has the settings for Git that programs in the image need. It only counts if the system's
#     configuration includes it, which hotdesk writes.
#   - /usr/lib/hotdesk/tidy has to run in the root folder of a system after packages were installed in it that should
#     stay for other VMs. The package sources are in /etc/apt/sources.list.d: debian.sources and security.sources.
#   - With hotdesk.return-memory on the kernel's command line, the VM drops cached files while it is idle, so that it can
#     give their memory back to the host.
#   - Docker does not run. Starting docker.socket is enough: the first program that connects to it starts the
#     rest. The user agent may use it. All data is in /var/lib/docker.
#     It can be used in another VM.
{
  lib,
  attr,
  buildEnv,
  callPackage,
  closureInfo,
  e2fsprogs,
  fakeroot,
  ghostty,
  kitty,
  nix,
  runCommand,
  sing-box,
  sqlite,
  writeText,
  # The flake that the packages come from
  nixpkgs,
}:

let
  bridge = callPackage ./bridge.nix { };
  debian = callPackage ./debian.nix { };

  # Everything else is a Debian package.
  tools = buildEnv {
    name = "hotdesk-tools";
    paths = [
      nix
      sing-box
    ];
    pathsToLink = [
      "/bin"
      "/lib/systemd/system"
    ];
  };

  # What "nixpkgs" means in the VM. The same packages everywhere are found and downloaded faster.
  registry = writeText "registry.json" (
    builtins.toJSON {
      version = 2;
      flakes = [
        {
          from = {
            type = "indirect";
            id = "nixpkgs";
          };
          to = {
            type = "github";
            owner = "NixOS";
            repo = "nixpkgs";
          }
          # Missing if someone uses hotdesk with a nixpkgs from a folder.
          // lib.optionalAttrs (nixpkgs ? rev) {
            inherit (nixpkgs) lastModified narHash rev;
          };
        }
      ];
    }
  );

  cmdline = [
    "console=hvc0"
    "root=/dev/vda"
    "rootfstype=ext4"
    "rw"
    # Enlarging the image leaves inode tables to be cleared. Do not write gigabytes of zeros
    # to every copy for that.
    "rootflags=noinit_itable"
    # Restart instead of waiting for someone to look at a crash. The host notices it.
    "panic=-1"
    "reboot=t"
    # Only errors.
    "quiet"
    "systemd.show_status=error"
    "udev.log_level=3"
    # systemd would ask the console and wait for an answer that never comes.
    "TERM=dumb"
    "systemd.tty.term.console=dumb"
    "systemd.tty.rows.console=24"
    "systemd.tty.columns.console=80"
    # systemd pauses for a second after five mounts by default.
    "SYSTEMD_DEFAULT_MOUNT_RATE_LIMIT_BURST=1000"
    # Undone by hotdesk-settle.service once the VM is ready.
    "rcupdate.rcu_expedited=1"
    "maxcpus=4"
    # Only this one, even if a kernel has others, such as SELinux, which Debian does not set up.
    "lsm=landlock"
  ];
in
runCommand "hotdesk-vm-image"
  {
    nativeBuildInputs = [
      attr
      e2fsprogs
      fakeroot
      nix.out
      sqlite
    ];

    __structuredAttrs = true;
    # The programs are inside the image, so it does not need them in the store.
    unsafeDiscardReferences.out = true;

    passthru = { inherit bridge; };
  }
  ''
    export bridge=${bridge} debian=${debian} files=${./files} tools=${tools} registry=${registry}
    export closure=${closureInfo { rootPaths = [ tools ]; }}
    export archive=${debian.archive} date=${debian.date}
    export terminfo="${ghostty.terminfo} ${kitty.terminfo}"
    export cmdline=${lib.escapeShellArg (toString cmdline)}
    export out
    fakeroot bash ${./build.sh}
  ''
