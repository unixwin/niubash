# Niubash command quick reference

[Launcher](#launcher) · [Debugger](#debugger) · [Agent skill](#agent-skill) ·
[Plugins](#plugins) · [Shell help](#shell-help) · [Applets](#applets) · [WPM](#wpm)

The GENERATED tables are snapshots from `scripts/generate-skill.py`.
Keep their contents and markers intact. Use local help for the running version.

## Launcher

`niu --help` lists startup options and host commands. `niu help` lists
dedicated topics such as `niu help keys`. For a script or one-shot command,
check its exit status. For `niu doctor` read the individual rows, including
advisory checks. A successful exit alone does not certify a healthy install.

```text
<!-- BEGIN GENERATED:launcher-verbs -->
Usage:  niu [GNU long option] [option] ...
        niu [GNU long option] [option] script-file ...
        niu -c <cmd>         Run a command then exit
        niu -C <cmd>         Run one REPL-style command then exit
        niu setup           Re-run prompt/plugin setup
        niu font            Nerd Font detection & install recommendations
        niu doctor          Health-check the installation
        niu <script> [args]  Run a script file

  self-update               REPL command: update Niubash and exit this shell
  update-niubash            Alias for self-update
<!-- END GENERATED:launcher-verbs -->
```

- Ordinary `niu -c` and script runs skip the interactive rc and plugin loader.
  Inspect `NIU_ENV` and then `BASH_ENV` for non-interactive initialization.
  `-C` uses REPL startup for one command. `--cwd-state <file>` lets a host
  restore and record the directory across launches.
- `niu --encoded-command <b64>`, `niu --ec <b64>` and the case-insensitive
  `niu -EncodedCommand <b64>` accept standard Base64 of UTF-8 script text.
  PowerShell's own encoded command uses UTF-16LE. Encode for the receiver.
  An optional `v1:` prefix guards a leading slash in transit through MSYS.
- For commands containing private-use Unicode characters, compare the
  actual output bytes using the intended quoting. Test single and double
  quotes separately if a character changes or disappears.
- `niu config list` and `niu config get <key>` report settings and sources.
  `niu config migrate` can append translated settings to the rc and rename
  the old config. `niu setup` can create a missing rc.
- `--install-wt-shortcuts` is a deprecated no-op in this version.
- Bundled `bash.exe` and `sh.exe` normally hardlink to `niu.exe`. A forwarding
  shim can substitute where hardlinks fail. The invoked name selects the
  compatibility interface. Check which executable PATH resolves.

## Debugger

`niu --debug script.sh [args...]` starts the interactive debugger. Supply
debugger commands through the controlling terminal. Use `source <file>`
inside it for a command file. For tracing alone, use `niu -x script.sh`.

`niu --dap script.sh` serves the Debug Adapter Protocol over stdio.
Without a script, the client supplies one with its launch request.
`niu --debug --dap script.sh` is the explicit editor form.

Check `niu --help` on older versions. The native frontends arrived in 1.5.0.
In 1.4.4, `--debug` enables extdebug. In current releases `--debug` with
`-c`, `-s` or `-i` also skips the interactive debugger. `--debugger` is the
bashdb mode in the launcher help. Check the starter separately.

## Agent skill

Use `niu skill --help` at the parent level. Check `niu skill status --target all`
for codex, claude, zcode and cursor, or specify the original target.
Bare `status` and `install` default to Claude. A directory target is the
skills root. Use `dir:<path>` for a bare directory name.

Read the target rows. The displayed digest covers the embedded SKILL.md,
while status compares each bundled file. If installation or refresh is
requested, use `niu skill install --target <target>` for the intended target.
It overwrites bundled files under that target's `niubash/` directory.

## Plugins

Use `niu plugin --help` for the local command set. Inspect sources before
enabling them because their code can run on interactive startup.

```text
<!-- BEGIN GENERATED:plugin-verbs -->
  plugin add <id|owner/repo|url|path>
                            Install an external plugin source
  plugin list [--json]      Sources, their assets, activation state
  plugin enable|disable <t> Activate or deactivate a source or asset
  plugin update|sync|restore|rollback|clean
                            Lockfile verbs (vim-plug/lazy.nvim-style)
  plugin migrate-rc [--diff]
                            Read-only migration report for legacy managed
                            blocks (never writes the rc)
  plugin migrate            One-time conversion of pre-1.5.0 TOML plugin
                            data (distros, spec, source registry,
                            bootstrap ledger, mirrors) to JSON
  plugin discover [--verbose]
                            Read-only overview of external plugin sources
  plugin source <command>   Full source protocol (add/remove/update/
                            rollback/list)
  plugin recipe <command>   Recipe index (list/show/add)
  plugin distro <command>   Collections (list/import/remove/apply)
  plugin mirror <command>   Git fetch mirroring (list/show/set)
  plugin ui                 Menu UI (sections by state, same verbs)
  plugin tui                Full-screen plugin manager (preview pane, single-key)
<!-- END GENERATED:plugin-verbs -->
```

## Shell help

In the running shell use `help <name>` or `help -s '*'`. The captured
synopses can lag the running version. Check `type -a <name>` for actual
resolution before assuming a help entry runs as a built-in.

<!-- BEGIN GENERATED:builtin-table -->
| Command | Synopsis |
| --- | --- |
| `!` | ! PIPELINE |
| `%` | job_spec [&] |
| `(( ... ))` | (( expression )) |
| `.` | . [-p path] filename [arguments] |
| `:` | : |
| `[` | [ arg... ] |
| `[[ ... ]]` | [[ expression ]] |
| `alias` | alias [-p] [name[=value] ... ] |
| `bg` | bg [job_spec ...] |
| `bind` | bind [-lpsvPSVX] [-m keymap] [-f filename] [-q name] [-u name] [-r keyseq] [-x keyseq:shell-command] [keyseq:readline-function or readline-command] |
| `break` | break [n] |
| `builtin` | builtin [shell-builtin [arg ...]] |
| `caller` | caller [expr] |
| `case` | case WORD in [PATTERN [\| PATTERN]...) COMMANDS ;;]... esac |
| `cd` | cd [-L\|[-P [-e]]] [-@] [dir] |
| `command` | command [-pVv] command [arg ...] |
| `compgen` | compgen [-V varname] [-abcdefgjksuv] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [word] |
| `complete` | complete [-abcdefgjksuv] [-pr] [-DEI] [-o option] [-A action] [-G globpat] [-W wordlist] [-F function] [-C command] [-X filterpat] [-P prefix] [-S suffix] [name ...] |
| `compopt` | compopt [-o\|+o option] [-DEI] [name ...] |
| `continue` | continue [n] |
| `coproc` | coproc [NAME] command [redirections] |
| `declare` | declare [-aAfFgiIlnrtux] [name[=value] ...] or declare -p [-aAfFilnrtux] [name ...] |
| `dirs` | dirs [-clpv] [+N] [-N] |
| `disown` | disown [-h] [-ar] [jobspec ... \| pid ...] |
| `echo` | echo [-neE] [arg ...] |
| `enable` | enable [-a] [-dnps] [-f filename] [name ...] |
| `eval` | eval [arg ...] |
| `exec` | exec [-cl] [-a name] [command [argument ...]] [redirection ...] |
| `exit` | exit [n] |
| `export` | export [-fn] [name[=value] ...] or export -p [-f] |
| `false` | false |
| `fc` | fc [-e ename] [-lnr] [first] [last] or fc -s [pat=rep] [command] |
| `fg` | fg [job_spec] |
| `for` | for NAME [in WORDS ... ] ; do COMMANDS; done |
| `for ((` | for (( exp1; exp2; exp3 )); do COMMANDS; done |
| `function` | function name { COMMANDS ; } or name () { COMMANDS ; } |
| `getopts` | getopts optstring name [arg ...] |
| `hash` | hash [-lr] [-p pathname] [-dt] [name ...] |
| `help` | help [-dms] [pattern ...] |
| `history` | history [-c] [-d offset] [n] or history -anrw [filename] or history -ps arg [arg...] |
| `if` | if COMMANDS; then COMMANDS; [ elif COMMANDS; then COMMANDS; ]... [ else COMMANDS; ] fi |
| `jobs` | jobs [-lnprs] [jobspec ...] or jobs -x command [args] |
| `kill` | kill [-s sigspec \| -n signum \| -sigspec] pid \| jobspec ... or kill -l [sigspec] |
| `let` | let arg [arg ...] |
| `local` | local [option] name[=value] ... |
| `logout` | logout [n] |
| `mapfile` | mapfile [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [-C callback] [-c quantum] [array] |
| `popd` | popd [-n] [+N \| -N] |
| `printf` | printf [-v var] format [arguments] |
| `pushd` | pushd [-n] [+N \| -N \| dir] |
| `pwd` | pwd [-LP] |
| `read` | read [-Eers] [-a array] [-d delim] [-i text] [-n nchars] [-N nchars] [-p prompt] [-t timeout] [-u fd] [name ...] |
| `readarray` | readarray [-d delim] [-n count] [-O origin] [-s count] [-t] [-u fd] [-C callback] [-c quantum] [array] |
| `readonly` | readonly [-aAf] [name[=value] ...] or readonly -p |
| `return` | return [n] |
| `select` | select NAME [in WORDS ... ;] do COMMANDS; done |
| `set` | set [-abefhkmnptuvxBCEHPT] [-o option-name] [--] [-] [arg ...] |
| `shift` | shift [n] |
| `shopt` | shopt [-pqsu] [-o] [optname ...] |
| `source` | source [-p path] filename [arguments] |
| `suspend` | suspend [-f] |
| `test` | test [expr] |
| `time` | time [-p] pipeline |
| `times` | times |
| `trap` | trap [-Plp] [[action] signal_spec ...] |
| `true` | true |
| `type` | type [-afptP] name [name ...] |
| `typeset` | typeset [-aAfFgiIlnrtux] name[=value] ... or typeset -p [-aAfFilnrtux] [name ...] |
| `ulimit` | ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit] |
| `umask` | umask [-p] [-S] [mode] |
| `unalias` | unalias [-a] name [name ...] |
| `unset` | unset [-f] [-v] [-n] [name ...] |
| `until` | until COMMANDS; do COMMANDS-2; done |
| `variables` | variables - Names and meanings of some shell variables |
| `wait` | wait [-fn] [-p var] [id ...] |
| `while` | while COMMANDS; do COMMANDS-2; done |
| `{ ... }` | { COMMANDS ; } |
<!-- END GENERATED:builtin-table -->

## Applets

These names come from completion files. For registered commands use
`winuxcmd --list-all`. Check `command -v <name>` and `wpm links list`
for availability in this session.

```text
<!-- BEGIN GENERATED:applets -->
[ arch awk b2sum base32 base64 basename basenc cal cat chattr chcon chgrp chmod chown
chroot cksum clear cmp col column comm cp cpio csplit cut cygpath d2u date dd df diff
diff3 dir dircolors dirname dos2unix du echo egrep env envsubst expand expr factor false
fgrep file find fmt fold free gawk getconf getfacl getopt grep groups head hexdump
hmac256 hostid hostname id infocmp install join kill killall ldd less ln locale locate
logger logname look ls lsattr lsof man md5sum mkdir mkfifo mkgroup mknod mkpasswd mktemp
more mpicalc mv namei nice nl nohup nproc numfmt od paste patch pathchk pgrep pidof
pinky pkill pldd pr printenv printf ps ptx pwd readlink realpath regtool renice reset
rev rm rmdir runcon sdiff sed seq sha1sum sha224sum sha256sum sha384sum sha512sum shred
shuf sleep sort split stat stdbuf strings stty sum sync tac tail tee test tic time
timeout toe top touch tput tr tree true truncate tsort tty tzset u2d uname unexpand uniq
unix2dos unlink updatedb uptime users vdir vmstat w watch wc whereis which who whoami
wpm xargs xxd yes
<!-- END GENERATED:applets -->
```

## WPM

Use `wpm installed` for package state, `wpm list --all` for the full
index and `wpm search <command>` to identify a package. For a missing
link, inspect `wpm links list` before planning any repair. The full
workflow is in the WPM reference linked from SKILL.md.
