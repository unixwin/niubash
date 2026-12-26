# Source from the interactive Niubash prompt to preserve gsudo's actual parent.
printf 'shell=%s BASH_VERSION=%s BASH=%s SHELL=%s NIU_SHELL=%s\n' "$0" "$BASH_VERSION" "$BASH" "$SHELL" "$NIU_SHELL"
gsudo.exe --debug status
printf 'gsudo_status_exit=%s\n' "$?"
