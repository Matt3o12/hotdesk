# A link itself is covered, and not the file that it leads to. That can be in the project.
hide_file() {
  if [ -L "$2" ] || [ -f "$2" ]; then
    mount --no-canonicalize --bind -- "$1" "$2"
  fi
}
