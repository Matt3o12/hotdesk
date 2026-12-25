
# Bash ends a word at each colon, but keys of caches such as ":global" start with one. This puts the word together for
# hotdesk, and removes the colon from the result, because Bash only replaces what comes after it.
_hotdesk() {
  local colon=$COMP_CWORD rest=
  if [[ ${COMP_WORDS[colon]} != : ]]; then
    rest=${COMP_WORDS[colon]}
    colon=$((colon - 1))
  fi
  if ((colon < 2)) || [[ ${COMP_WORDS[colon]} != : || ${COMP_WORDS[colon - 1]} != --key ]]; then
    _clap_complete_hotdesk "$@"
    return
  fi
  local words=("${COMP_WORDS[@]:0:colon}" ":$rest")
  local COMP_WORDS=("${words[@]}") COMP_CWORD=$colon
  _clap_complete_hotdesk "$1" ":$rest"
  COMPREPLY=("${COMPREPLY[@]#:}")
}
complete -o nospace -o bashdefault -F _hotdesk hotdesk
