# Runs as root in the VM that has written a new disk. The host stops the VM without a warning after that, and only keeps
# a disk that was unmounted.
set -eu
folder=/run/hotdesk/new-dev-shell
disk=$(findmnt --noheadings --output SOURCE "$folder")
# Fails if something could not be written, for example because the host's disk is full.
sync -f "$folder"
umount "$folder"
sync "$disk"
