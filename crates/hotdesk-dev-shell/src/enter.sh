# Enters the dev shell of the project. /etc/profile reads this in every login shell, after it has reset
# PATH. Programs that are started from there get the same environment.
if [ -n "${HOTDESK_DEV_SHELL_PATH-}" ]; then
  # Already inside
  export PATH="$HOTDESK_DEV_SHELL_PATH"
elif [ -n "${BASH_VERSION-}" ]; then
  # What hotdesk and the system have set stays as it is, such as the proxy, Claude's variables and an
  # interactive SHELL. A project may know better about paths, the language and the editor.
  hotdesk_kept=$(
    unset PATH XDG_DATA_DIRS LANG EDITOR PWD OLDPWD SHLVL _
    export -p
  )
  # A command that fails in the shell's start-up hook must not end the session, also with "bash -e".
  case $- in *e*) hotdesk_errors=-e ;; *) hotdesk_errors=+e ;; esac
  set +e
  # Without these two, a hook that ends or replaces the shell would end the session without a word.
  trap 'echo "hotdesk: the start-up hook of the dev shell has ended the session (exit $?). \
--dev-shell none starts without it" >&2' EXIT
  hotdesk_trap=$(trap -p EXIT)
  # shellcheck disable=SC2329 # The hook calls it.
  exec() {
    if [ "$BASH_SUBSHELL" -gt 0 ]; then builtin exec "$@"; fi
    echo "hotdesk: the start-up hook of the dev shell uses 'exec $*', which is left out" >&2
  }
  # The hook must not wait for input, or write into the output of a program.
  # shellcheck disable=SC1091
  . /etc/hotdesk/dev-shell < /dev/null >&2
  unset -f exec
  # The hook may have set its own.
  if [ "$(trap -p EXIT)" = "$hotdesk_trap" ]; then trap - EXIT; fi
  # Complains about variables that the hook has made read-only.
  eval "$hotdesk_kept"
  set "$hotdesk_errors"
  unset hotdesk_kept hotdesk_errors hotdesk_trap
  export HOTDESK_DEV_SHELL_PATH="$PATH"
fi
