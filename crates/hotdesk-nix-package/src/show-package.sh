# A function for the setup script. It shows a package and what it depends on at the usual places in the Nix store, and
# tells Nix about them. Otherwise, Nix would try to replace them once something else needs the same.
#
# The dev shell can have something with the same name, which comes from a VM that has run the project's flake. That is why
# everything here covers what is already there. It can also be a link, which would lead mkdir, touch and mount to another
# place, such as /etc. So only a real folder or file stays below.

# $1: the folder with the disk
show_package() {
  folders=
  files=
  wrong=
  for path in "$1"/store/*; do
    place=/nix/store/${path##*/}
    if [ -L "$path" ]; then
      rm -rf -- "$place"
      cp -P -- "$path" "$place"
      continue
    elif [ -d "$path" ]; then
      folders="$folders $place"
      if [ -L "$place" ] || { [ -e "$place" ] && [ ! -d "$place" ]; }; then wrong="$wrong $place"; fi
    else
      files="$files $place"
      if [ -L "$place" ] || { [ -e "$place" ] && [ ! -f "$place" ]; }; then wrong="$wrong $place"; fi
    fi
    echo "$path $place none bind"
  done > /run/hotdesk/package
  # Names in the store never contain spaces. One program for all of them saves time.
  # shellcheck disable=SC2086
  [ -z "$wrong" ] || rm -rf -- $wrong
  # shellcheck disable=SC2086
  [ -z "$folders" ] || mkdir -p -- $folders
  # shellcheck disable=SC2086
  [ -z "$files" ] || touch -- $files
  mount --all --fstab /run/hotdesk/package
  # Nothing was built, see `nix.rs` in hotdesk-extensions.
  touch -d @1 /nix/store
  # The daemon of Nix waits for this, but not the session.
  systemctl start --no-block hotdesk-package.service
}
