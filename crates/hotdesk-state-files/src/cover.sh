# Puts copies over what is in the state. That can be anything, for example links, but nothing that the user needs.
# Another session can do the same at this moment.

need_folder() {
  if [ -L "$1" ] || [ ! -d "$1" ]; then
    rm -rf -- "$1"
    runuser -u agent -- mkdir -p -- "$1"
  fi
}

# If somebody puts a link at the place now, it is covered itself, or this fails for a folder. The copy can be a link into
# the Nix store, and that one has to be followed. A link in place of a folder around the place would still be followed.
cover() {
  mount --no-canonicalize --bind -- "$(realpath -- "$1")" "$2"
}

cover_folder() {
  [ -d "$1" ] || { rm -f -- "$1"; runuser -u agent -- mkdir -p -- "$1"; }
  # Otherwise, a link there would decide where this ends up.
  need_folder "$(dirname -- "$2")"
  need_folder "$2"
  cover "$1" "$2"
}

cover_file() {
  need_folder "$(dirname -- "$2")"
  if [ -L "$2" ] || [ ! -f "$2" ]; then
    rm -rf -- "$2"
    runuser -u agent -- touch -- "$2"
  fi
  cover "$1" "$2"
}
