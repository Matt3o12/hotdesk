# A function for the setup script. It lets the VM run programs for x86_64.

# $1: whether the session depends on it, $2: the tag of the share with Rosetta
enable_rosetta() {
  # Only a kernel that is not hotdesk's own could be without it.
  if [ ! -d /proc/sys/fs/binfmt_misc ]; then
    echo "the VM has no Rosetta: its kernel cannot start programs with another one" >&2
    [ "$1" = false ] || exit 1
    return 0
  fi
  mkdir -p /run/rosetta /etc/binfmt.d
  mount -t virtiofs -o ro "$2" /run/rosetta
  # The values are those of Apple's documentation, "Running Intel Binaries in Linux VMs". The flags at the end:
  #   P  programs see the name with which they were started
  #   O  they can be started without the right to read them
  #   C  setuid works
  #   F  Rosetta is opened now, so that it is also there in containers, which do not see its folder
  # systemd has its own copy, because it forgets all others when it is restarted, for example by a package.
  printf '%s%s%s\n' ':rosetta:M::' \
    '\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00\x3e\x00:\xff\xff\xff\xff\xff\xfe\xfe\x00\xff\xff\xff\xff\xff\xff\xff\xff\xfe\xff\xff\xff' \
    ':/run/rosetta/rosetta:POCF' > /etc/binfmt.d/rosetta.conf
  cat /etc/binfmt.d/rosetta.conf > /proc/sys/fs/binfmt_misc/register
}
