# Installs security updates on the disk with a new system. It runs as root in a VM that has started from the same image,
# but is not changed itself. All packages come from the disk's own package sources, and apt checks their signatures.
#
# $1: a server that stands in for those of Debian, only in tests
#
# It ends with status 3 if the disk would get the same packages as in /run/hotdesk/update/current. apt's messages go to
# standard output, and those for the user to standard error.
set -euo pipefail
exec 3>&2 2>&1

new=/run/hotdesk/new-system
input=/run/hotdesk/update
export LC_ALL=C DEBIAN_FRONTEND=noninteractive

# Only this script and what it starts see these, and all of it is gone at the end.
mount --rbind /dev "$new/dev"
mount -t proc proc "$new/proc"
mount -t sysfs sysfs "$new/sys"
mount -t tmpfs tmpfs "$new/run"
# Packages would replace the link /var/lock with a folder if it led nowhere.
mkdir -m 1777 "$new/run/lock"
mount -t tmpfs tmpfs "$new/tmp"
# Downloads do not have to take space on the new disk.
mkdir -p /var/cache/hotdesk-update/{archives,lists}/partial
mount --bind /var/cache/hotdesk-update/archives "$new/var/cache/apt"
mount --bind /var/cache/hotdesk-update/lists "$new/var/lib/apt/lists"
# Debian's packages ask this program whether they may start their services.
policy=$new/usr/sbin/policy-rc.d
printf '#!/bin/sh\nexit 101\n' > "$policy"
chmod 755 "$policy"

mkdir "$new/run/update"
cp "$new"/etc/apt/sources.list.d/*.sources "$new/run/update"
if [ -n "$1" ]; then
  cp "$input/key" "$new/run/update/key"
  sed -i -E "s#^URIs: .*/debian(/[0-9TZ]+)?\$#URIs: $1/debian#; s#^URIs: .*/debian-security\$#URIs: $1/debian-security#
    s#^Signed-By: .*#Signed-By: /run/update/key#" "$new"/run/update/*.sources
fi
cat > "$new/run/update/apt.conf" << 'EOF'
// The proxy of the host, which only allows what this needs
Acquire::http::Proxy "socks5h://127.0.0.1:1080";
Acquire::Languages "none";
Acquire::Retries "2";
// Otherwise, a server that does not answer looks like one without updates.
APT::Update::Error-Mode "any";
APT::Get::Assume-Yes "true";
APT::Get::Upgrade-Allow-New "true";
// The image has changed some files on purpose. Only a finished disk is kept, so it is enough to write everything at the end.
Dpkg::Options { "--force-confdef"; "--force-confold"; "--force-unsafe-io"; };
EOF

in_new() { chroot "$new" /usr/bin/env APT_CONFIG=/run/update/apt.conf "$@"; }
apt_get() { in_new apt-get -q "${sources[@]}" "$@"; }
# The packages that apt leaves out, although there is an update, with a space before each one
held_back() {
  apt_get --simulate upgrade | awk '
    /^[^ ]/ { is_list = /kept back:$/; next }
    is_list { for (i = 1; i <= NF; i++) printf " %s", $i }'
}

echo "hotdesk: looking for security updates for the system of the VMs" >&3
sources=(-o Dir::Etc::sourcelist=/run/update/security.sources -o Dir::Etc::sourceparts=/dev/null)
apt_get update
held=$(held_back)
if [ -n "$held" ]; then
  # An update can need a package that the image does not have. The other packages are only needed for that, and their
  # list is much larger.
  sources=(-o Dir::Etc::sourcelist=/dev/null -o Dir::Etc::sourceparts=/run/update)
  apt_get update
  held=$(held_back)
fi
# Some need a newer package than there is, or the removal of one. The host looks for this line.
[ -z "$held" ] || echo "hotdesk: held back:$held"
# The names of the files stand for the versions of all packages, because the image is always the same.
apt_get -q --print-uris upgrade | sed -nE "s/^'[^']+' ([^ ]+) .*/\1/p" | sort > /run/hotdesk/packages
if cmp -s /run/hotdesk/packages "$input/current"; then
  exit 3
fi
echo "hotdesk: installing updates, which can take a minute. Packages: $(wc -l < /run/hotdesk/packages)" >&3
apt_get upgrade
problems=$(in_new dpkg --audit)
[ -z "$problems" ] || { echo "$problems"; exit 1; }

rm "$policy"
umount "$new/var/cache/apt" "$new/var/lib/apt/lists"
in_new /usr/lib/hotdesk/tidy
