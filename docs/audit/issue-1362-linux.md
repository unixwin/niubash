# Linux CLI integration check after v1.5.9

Refs #1362. On Debian 13 x86_64, all eight probes below matched GNU Bash
5.2.37(1) on stdout, stderr and exit status. The tested source was main
`74d46426c092bd03b1f57d445918d3ee18987fd7`, 32 commits past v1.5.9
(`06c99369`). The binary still reports Niubash 1.5.9 and Rubash
`83db5d858754`, matching the source pin.

This covers native Linux executables with Bash integration scripts. It excludes
Windows release binaries, Windows home-path handling, Wine, Zsh and keyboard
interaction. The probes call prompt hooks explicitly where `-i -c` would
otherwise skip a prompt cycle.

## Observations

Each row gives the same result for `target/debug/niu --norc -i -c "$probe"`
and `/bin/bash --norc -i -c "$probe"`. Commands are abbreviated here and
given in full below. `\n` means LF and `""` means zero bytes. Compare both
streams as well as the shell exit code. The mise trust message is expected.

| Set | Tool | Version | Commands exercised | stdout | stderr | Exit |
| --- | --- | --- | --- | --- | --- | ---: |
| A | mise | 2026.12.19 | `mise activate bash`, `cd demo`, `cd ..` | `enter=inside\nleave=unset\n` | `mise trusted ~/demo\n` | 0 |
| B | mise | 2026.12.18 | `mise activate bash`, `cd demo`, `cd ..` | `enter=inside\nleave=unset\n` | `mise trusted ~/demo\n` | 0 |
| A | atuin | 18.29.0 | `atuin init bash`, `__atuin_preexec`, `__atuin_precmd`, `atuin history list` | `echo niu1362 exit=0\n` | `""` | 0 |
| B | atuin | 18.28.0 | `atuin init bash`, `__atuin_preexec`, `__atuin_precmd`, `atuin history list` | `echo niu1362 exit=0\n` | `""` | 0 |
| A | zoxide | 0.11.0 | `zoxide init bash`, `zoxide add`, `zoxide query demo`, `z demo` | `jump=demo\n` | `""` | 0 |
| B | zoxide | 0.10.0 | `zoxide init bash`, `zoxide add`, `zoxide query demo`, `z demo` | `jump=demo\n` | `""` | 0 |
| A | starship | 1.28.1 | `starship init bash`, `true \| false`, `starship_precmd`, `starship prompt --status=7` | `status=1 pipe=0 1 ps1=~ code=1\n~ code=7` | `""` | 0 |
| B | starship | 1.28.0 | `starship init bash`, `true \| false`, `starship_precmd`, `starship prompt --status=7` | `status=1 pipe=0 1 ps1=~ code=1\n~ code=7` | `""` | 0 |

- mise's generated `cd` wrapper applied and removed the variable without an
  extra manual hook. zoxide jumped to the queried path. Neither emitted a
  command lookup error. Running zoxide 0.11.0 before the first prompt hook
  produced a configuration warning in both shells.
- Atuin ends history in the background. An exploratory run without the initial
  history read or delay saw `index host_idx already exists` on 18.28.0 in niu
  and occasional unfinished entries (`exit=-1`) in Bash. The matrix measures
  an initialized database with bounded polling. Cold-start reliability remains
  unverified. The recorded command is a synthetic hook argument.
- Starship rendered the home directory as `~`. The failed pipeline supplied
  status 1 and both pipeline elements to the prompt. The explicit status 7
  render produced no trailing newline.

## Reproduce

Use the revision above with a clean sibling checkout of unixwin/rubash at
`83db5d8587549a0a6efec1c15e0ab5c5b300298b`. From the niubash root run
`CARGO_PROFILE_DEV_DEBUG=0 cargo build --locked --bin niu` and
`target/debug/niu --version`. This run used Rust 1.99.1.

For each set, put the four extracted executables in one directory. Use
`https://github.com/OWNER/REPO/releases/download/vVERSION/ARCHIVE` with the
versions above. The downloaded archives matched the SHA-256 digests on
their respective GitHub releases.

| OWNER/REPO | ARCHIVE |
| --- | --- |
| jdx/mise | `mise-vVERSION-linux-x64.tar.gz` |
| atuinsh/atuin | `atuin-x86_64-unknown-linux-gnu.tar.gz` |
| ajeetdsouza/zoxide | `zoxide-VERSION-x86_64-unknown-linux-musl.tar.gz` |
| starship/starship | `starship-x86_64-unknown-linux-gnu.tar.gz` |

Save the following block as `accept.py` outside the checkout and run
`python3 /path/to/accept.py /path/to/A /path/to/B` from the root.
The util-linux `script` command supplies a controlling terminal and propagates
the exit code. Each invocation has a fresh home and separate output files.
The script prints the version header followed by each shell's byte strings
and status for comparison with the table.

```python
from pathlib import Path
import subprocess as sp
import sys
import tempfile

checks = {
    "mise": r"""
mise trust "$HOME/demo/mise.toml" &&
eval "$(mise activate bash)" &&
cd demo && printf 'enter=%s\n' "${NIU1362-unset}" &&
cd .. && printf 'leave=%s\n' "${NIU1362-unset}"
""",
    "atuin": r"""
eval "$(atuin init bash)" &&
atuin history list --cmd-only &&
__atuin_preexec 'echo niu1362' && test -n "$ATUIN_HISTORY_ID" &&
__atuin_precmd && test -z "$ATUIN_HISTORY_ID" || exit 1
sleep 0.5
for i in {1..40}; do
    row=$(atuin history list --format '{command} exit={exit}') || exit 2
    if [[ $row == 'echo niu1362 exit=0' ]]; then break; fi
    sleep 0.1
done
printf '%s\n' "$row"
test "$row" = 'echo niu1362 exit=0'
""",
    "zoxide": r"""
eval "$(zoxide init bash)" &&
eval "$PROMPT_COMMAND" &&
zoxide add "$HOME/demo" &&
dest=$(zoxide query demo) && test "$dest" = "$HOME/demo" &&
z demo && test "$PWD" = "$dest" && printf 'jump=%s\n' "${PWD##*/}"
""",
    "starship": r"""
eval "$(starship init bash)" || exit 1
true | false
starship_precmd
printf 'status=%s pipe=%s ps1=%s\n' "$STARSHIP_CMD_STATUS" "${STARSHIP_PIPE_STATUS[*]}" "$PS1"
starship prompt --status=7
""",
}

if len(sys.argv) != 3:
    sys.exit("Supply the two tool directories, A then B")
for arg in sys.argv[1:]:
    bindir = Path(arg).resolve()
    for tool, probe in checks.items():
        for shell in (Path("target/debug/niu").resolve(), Path("/bin/bash")):
            with tempfile.TemporaryDirectory() as d:
                home = Path(d)
                (home / "demo").mkdir()
                (home / ".config/atuin").mkdir(parents=True)
                (home / ".config/atuin/config.toml").write_text("auto_sync = false\nupdate_check = false\n")
                (home / "demo/mise.toml").write_text('[env]\nNIU1362 = "inside"\n')
                (home / "starship.toml").write_text("""
add_newline = false
format = "$directory$status"
[directory]
format = "$path"
[status]
disabled = false
format = " code=$status"
""")
                env = dict(HOME=d, PATH=f"{bindir}:/usr/bin:/bin",
                           TERM="xterm", LANG="C.UTF-8", USER="tester", MISE_OFFLINE="1",
                           STARSHIP_CONFIG=f"{d}/starship.toml", runner=str(shell), probe=probe)
                version = sp.check_output([bindir / tool, "--version"], env=env, cwd=d)
                if shell.name == "niu":
                    print(version.splitlines()[0].decode(), flush=True)
                cmd = 'exec "$runner" --norc -i -c "$probe" >out 2>err'
                p = sp.run(["script", "-qec", cmd, "/dev/null"], cwd=d, env=env,
                           stdin=sp.DEVNULL, timeout=45)
                print(shell.name, (home / "out").read_bytes(),
                      (home / "err").read_bytes(), p.returncode, flush=True)
```
