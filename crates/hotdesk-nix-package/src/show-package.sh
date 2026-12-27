# A function for the setup script. It shows a package and what it depends on at the usual places in the Nix store, and
# tells Nix about them. Otherwise, Nix would try to replace them once something else needs the same.

# $1: the folder with the disk
show_package() {
  folders=
  files=
  for path in "$1"/store/*; do
    place=/nix/store/${path##*/}
    # The system or the dev shell can have the same.
    if [ -e "$place" ] || [ -L "$place" ]; then
      continue
    elif [ -L "$path" ]; then
      cp -P -- "$path" "$place"
      continue
    elif [ -d "$path" ]; then
      folders="$folders $place"
    else
      files="$files $place"
    fi
    echo "$path $place none bind"
  done > /run/hotdesk/package
  # Names in the store never contain spaces. One program for all of them saves time.
  # shellcheck disable=SC2086
  [ -z "$folders" ] || mkdir -- $folders
  # shellcheck disable=SC2086
  [ -z "$files" ] || touch -- $files
  mount --all --fstab /run/hotdesk/package
  # Nothing was built, see hotdesk-nix.
  touch -d @1 /nix/store
  # The daemon of Nix waits for this, but not the session.
  systemctl start --no-block hotdesk-package.service
}
