# $1: a folder, others: the names of the folders in it that stay. Everything else is deleted, also a link with such a
# name, because an agent decides what is in there.
keep_only() {
  parent=$1
  shift
  for entry in "$parent"/* "$parent"/.[!.]* "$parent"/..?*; do
    [ -e "$entry" ] || [ -L "$entry" ] || continue
    if [ -d "$entry" ] && [ ! -L "$entry" ]; then
      for name; do
        [ "$entry" != "$parent/$name" ] || continue 2
      done
    fi
    rm -rf --one-file-system -- "$entry"
  done
}
