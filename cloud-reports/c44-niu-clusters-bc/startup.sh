printf 'start <%s> %s <%s> <%s>\n' "$0" "$#" "${1-}" "${2-}"
set -- y
case $ACTION in
  create) printf '%s\n' 'printf "created <%s> %s <%s>\\n" "$0" "$#" "$1"' > f ;;
  exit) exit 23 ;;
  rename) BASH_ARGV0=overridden ;;
esac
