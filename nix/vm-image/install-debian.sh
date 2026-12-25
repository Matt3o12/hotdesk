# Installs $debs into a folder and packs it into $out.
#
# The install scripts of Debian's packages expect to be root in their own system. A user
# namespace with a chroot provides that, and fakeroot remembers the owners and modes that
# the Nix sandbox does not allow.
set -euo pipefail

root=$PWD/root
mkdir "$root"

# Unpack everything first, so that there is something to chroot into. base-files is the
# first one because it creates /bin and similar links.
# shellcheck disable=SC2016,SC2086,SC2154
fakeroot -- bash -euc '
  root=$1; shift
  for deb in "$@"; do case $deb in *-base-files_*) dpkg-deb -x "$deb" "$root" ;; esac; done
  for deb in "$@"; do dpkg-deb -x "$deb" "$root"; done
' unpack "$root" $debs

mkdir -p "$root"/{build,dev,proc,tmp,var/lib/dpkg}
n=1000
for deb in $debs; do
  cp "$deb" "$root/build/$((n++)).deb"
done

cat > "$root/build/install" <<'EOF'
set -eu
export DEBIAN_FRONTEND=noninteractive HOME=/root LC_ALL=C
unset TMPDIR TMP TEMP TEMPDIR

: > /var/lib/dpkg/status
cp /usr/share/base-passwd/passwd.master /etc/passwd
cp /usr/share/base-passwd/group.master /etc/group

# Some packages can only be unpacked once those they depend on are configured. The first
# round stops at them, so a second one follows.
unpack() { dpkg --force-depends --force-confnew --skip-same-version --unpack /build/*.deb; }
unpack || { dpkg --configure -a || true; unpack; }
dpkg --configure -a

# vim-tiny only provides vi. The full vim takes over once it is installed.
update-alternatives --install /usr/bin/vim vim /usr/bin/vim.tiny 1

problems=$(dpkg --audit)
[ -z "$problems" ] || { echo "$problems"; exit 1; }
EOF

# Other groups than our own do not exist in the namespace, so do not even try them.
export FAKEROOTDONTTRYCHOWN=1
# shellcheck disable=SC2016
unshare --map-root-user --mount --pid --fork bash -euc '
  mount --rbind /dev "$1/dev"
  mount -t proc proc "$1/proc" || mount --rbind /proc "$1/proc"
  chroot=$(type -P chroot)
  export PATH=/usr/sbin:/usr/bin
  exec "$chroot" "$1" \
    /usr/bin/fakeroot-sysv -s /build/owners -- /bin/bash /build/install
' install "$root" > install.log 2>&1 || {
  cat install.log
  exit 1
}

mv "$root/build/owners" .
rm -r "$root/build"
# Real permissions only have to let us read everything. fakeroot knows the right ones.
chmod -R u+rwX "$root"
# shellcheck disable=SC2154
fakeroot -i owners -- tar --create --file "$out" --directory "$root" --sort=name --numeric-owner .
