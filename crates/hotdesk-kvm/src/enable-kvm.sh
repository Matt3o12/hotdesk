# A function for the setup script. It lets the user run VMs.

# $1: whether the session depends on it
enable_kvm() {
  # Only a kernel that is not hotdesk's own could be without it.
  if [ ! -c /dev/kvm ]; then
    echo "the VM has no KVM: its kernel does not offer it" >&2
    [ "$1" = false ] || exit 1
    return 0
  fi
  # udev sets the group and the mode later, and leaves the owner alone.
  chown agent /dev/kvm
  chmod 660 /dev/kvm
  # Without huge pages, a VM in the VM takes many seconds to start. Hypervisors ask for them, also for
  # memory that they share with other processes.
  echo madvise > /sys/kernel/mm/transparent_hugepage/enabled
  echo advise > /sys/kernel/mm/transparent_hugepage/shmem_enabled
}
