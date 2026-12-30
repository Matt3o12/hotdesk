# Turns the plain Debian into the image. Runs under fakeroot, with variables from default.nix.
# shellcheck disable=SC2154
set -euo pipefail

mkdir -p root "$out"
tar --extract --file "$debian" --directory root --same-permissions
cd root

### Users

# Rewrites a file without changing its owner and mode.
edit() {
  local new
  new=$(sed "${@:2}" "$1")
  printf '%s\n' "$new" > "$1"
}

# Without a password. See etc/hotdesk/sshd_config.
edit etc/shadow 's/^root:[^:]*:/root::/'
echo 'agent:x:1000:1000::/home/agent:/bin/bash' >> etc/passwd
echo 'agent:x:1000:' >> etc/group
echo 'agent::20000:0:99999:7:::' >> etc/shadow
# The day of the last change would be that of the build.
edit etc/shadow 's/^\([^:]*:[^:]*\):[0-9]*:/\1:20000:/'
rm -f etc/{passwd,group,shadow,gshadow}-
cp -r etc/skel home/agent
# Buildx would invent an ID for each VM, and the build cache would get another copy of the same project each time.
mkdir -p home/agent/.docker/buildx
printf 0123456789abcdef > home/agent/.docker/buildx/.buildNodeID
chown -R 1000:1000 home/agent
chmod 700 home/agent
# Only the host may use the empty passwords, and its sshd does not use PAM.
edit etc/pam.d/common-auth 's/ nullok//'

members=
for i in {1..32}; do
  echo "nixbld$i:x:$((30000 + i)):30000:Nix build user:/var/empty:/usr/sbin/nologin" >> etc/passwd
  members+=${members:+,}nixbld$i
done
echo "nixbld:x:30000:$members" >> etc/group

### Our own files

cp -r --no-preserve=mode,ownership "$files"/. .
cp "$bridge/bin/hotdesk-bridge" usr/lib/hotdesk/bridge
cp "$bridge/bin/hotdesk-editor" usr/lib/hotdesk/hotdesk-editor
chmod 755 usr/lib/hotdesk/*
# Agents know this program for images in the clipboard.
ln -s /usr/lib/hotdesk/wl-paste usr/local/bin/wl-paste
chmod 440 etc/sudoers.d/agent
cp --no-preserve=mode,ownership "$registry" etc/nix/registry.json

# Debian calls it differently, because of another package.
ln -s /usr/bin/fdfind usr/local/bin/fd

# Git LFS has written it, in another order each time. See etc/hotdesk/git/image.
rm etc/gitconfig

# Terminals that Debian only knows by other names.
for package in $terminfo; do
  cp -rL --no-preserve=mode,ownership "$package/share/terminfo/." etc/terminfo/
done

### Package sources

# The archive of the same day as the packages in the image, so that others fit. Some of its lists
# are meant to be replaced within days, and apt would refuse the old ones. Everything is still
# signed.
rm -f etc/apt/sources.list
cat > etc/apt/sources.list.d/debian.sources << EOF
Types: deb
URIs: $archive/debian/$date
Suites: trixie trixie-updates
Components: main
Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg
Check-Valid-Until: no

Types: deb
URIs: $archive/debian-security/$date
Suites: trixie-security
Components: main
Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg
Check-Valid-Until: no
EOF

### Programs from Nix

# The daemon's socket needs its folder to exist.
# Nix would create .links by itself. See the end for why it has to be there.
mkdir -p nix/store/.links nix/var/nix/{daemon-socket,gcroots}
xargs cp -a --target-directory nix/store < "$closure/store-paths"
NIX_REMOTE="local?root=$PWD" USER=nobody nix-store --load-db < "$closure/registration"
# The same input should give the same image.
sqlite3 nix/var/nix/db/db.sqlite \
  "UPDATE ValidPaths SET registrationTime = $SOURCE_DATE_EPOCH; PRAGMA wal_checkpoint(TRUNCATE);" > /dev/null
rm -f nix/var/nix/db/db.sqlite-{shm,wal}
chown -R 0:0 nix
chown 0:30000 nix/store
chmod 1775 nix/store
ln -s "$tools" nix/var/nix/gcroots/hotdesk
ln -s "$tools"/bin/* usr/local/bin/

### Services

units=etc/systemd/system
enable() {
  mkdir -p "$units/$1.wants"
  ln -s "/$units/$2" "$units/$1.wants/$2"
}
mask() { ln -sf /dev/null "$units/$1"; }

ln -s "$tools"/lib/systemd/system/nix-daemon.{service,socket} "$units/"

enable sysinit.target hotdesk-ready.service
enable sysinit.target hotdesk-ssh.socket
enable sysinit.target hotdesk-proxy.socket
enable sysinit.target hotdesk-ports.socket
enable sysinit.target hotdesk-tunnel.service
enable multi-user.target hotdesk-builds.path
enable multi-user.target hotdesk-settle.service
enable multi-user.target hotdesk-time.service
enable sockets.target nix-daemon.socket

# sshd must not listen on the network.
mask ssh.service
mask ssh.socket
# The console only carries messages for the host.
mask console-getty.service
mask getty@.service
mask serial-getty@.service
# /tmp belongs on the disk, not in memory.
mask tmp.mount
# The system does not live long enough for maintenance.
for timer in usr/lib/systemd/system/*.timer; do mask "${timer##*/}"; done
# Generators look for things that this system does not have, and cost time.
mkdir -p etc/systemd/system-generators
for generator in usr/lib/systemd/system-generators/*; do
  ln -s /dev/null "etc/systemd/system-generators/${generator##*/}"
done

# Python's package would let the kernel start compiled Python files like programs. Nobody needs that, and the
# service that registers it would run at every start.
rm usr/lib/binfmt.d/python3*.conf

### Docker

# Debian would start it with the system. The extension [docker] starts the socket instead.
rm "$units"/{multi-user.target.wants/{docker,containerd}.service,sockets.target.wants/docker.socket}
# Only for people who use containerd by themselves, and 33 MB.
rm usr/bin/{ctr,containerd-shim,containerd-shim-runc-v1}

### Leftovers of the installation

rm -f etc/ssh/ssh_host_* var/lib/dbus/machine-id
rm -rf var/cache/apt/* var/cache/ldconfig/* var/lib/apt/lists/* var/log/*.log var/log/apt/*
# An empty file means that every VM gets an ID of its own.
: > etc/machine-id
ln -s /etc/machine-id var/lib/dbus/machine-id
# Without these, systemd repeats the work of a first start in every VM.
touch etc/.updated var/.updated

### Description for the host

# The host does not know otherwise which programs a VM has.
find usr/local/bin usr/bin -mindepth 1 ! -type d -printf '/%p\n' | LC_ALL=C sort > "$out/programs"

### Disk image

cd ..
# Little free space, because whoever uses the image enlarges it. The size is counted in
# blocks of 4 KB, and does not depend on the file system of the machine that builds it.
size=$(find root -printf '%s\n' | awk '{ n += int(($1 + 4095) / 4096) } END { print int(n / 256 * 1.1) + 64 }')
truncate --size "${size}M" "$out/root.img"
# No journal, because the disk is not used again after a crash. The two IDs are arbitrary,
# but always the same. Nothing uses them, because the kernel is told the device.
id=9b1d4c1e-6a0f-4a53-8f0e-3d8a6f2b7c55
mkfs.ext4 -q -L hotdesk -m 0 -O ^has_journal -U "$id" -E "nodiscard,hash_seed=$id" \
  -d root "$out/root.img"

# A dev shell can bring other packages, which an overlay shows next to those in here. Without this mark, it would also
# add files to folders that both have, and a dev shell could change the system.
find root/nix/store -mindepth 1 -maxdepth 1 -type d -printf 'ea_set /nix/store/%f trusted.overlay.opaque y\n' |
  LC_ALL=C sort > marks
debugfs -w -f marks "$out/root.img" > debugfs.log 2>&1
# It succeeds whatever happens.
marked=$(sed 's/^ea_set \([^ ]*\) .*/ea_list \1/' marks | debugfs -f - "$out/root.img" 2> /dev/null |
  grep -c '^  trusted.overlay.opaque (1) = "y"')
if [ "$marked" != "$(wc -l < marks)" ]; then
  cat debugfs.log >&2
  exit 1
fi
printf '%s\n' "$cmdline" > "$out/cmdline"
