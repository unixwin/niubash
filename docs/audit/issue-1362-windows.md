# Native Windows x64 CLI check for v1.5.9

Refs #1362. Ctrl+R opened Atuin search but Enter did not replay the selected
command. The explicit history hooks succeeded. The keyboard probe exercises the line
editor as well as the hooks.

This complements [the Linux main check](issue-1362-linux.md). The executable
here was the official `niubash-v1.5.9-win-x64.zip` on Windows 10 build 19044
(AMD64). `niu.exe --version` reported 1.5.9, Rubash `83db5d858754` and
WinuxCmd 1.2.10. No Wine, development build or physical keyboard was used.
The [Windows CI job](https://github.com/unixwin/niubash/actions/runs/52033251147/job/160884510153)
on `18caa55c` passed both backslash command-word tests. Those tests don't
exercise the live integrations below.

## ConPTY input

Each tool had a fresh `niu.exe --norc -i` session. Enter
`eval "$(mise activate bash)"` for mise or `eval "$(TOOL init bash)"` for
the others, substituting the executable name. Wait for the prompt after
each line. These are observations from a 150 × 30 ConPTY with pywinpty 3.1.2
and pyte 0.8.2. Terminal output combines stdout and stderr. All sessions
ended with an explicit `exit 0`.

| Tool | Input after initialization | Observed result |
| --- | --- | --- |
| mise 2026.12.18 | `cd demo`, `echo "rc=$? enter=${NIU1362-unset}"`, `cd ..`, repeat with `leave` | `rc=0 enter=inside` and `rc=0 leave=unset`. No extra hook call or `\typeset` error. |
| zoxide 0.11.0 | `cd demo`, `cd ..`, `zoxide query emo`, type `z emx`, Backspace (0x7f), `o`, Enter, then `echo "rc=$? here=${PWD##*/}"` | The prompt hook indexed the directory. The edited line was `z emo` and the check printed `rc=0 here=demo`. No manual `zoxide add`. |
| starship 1.28.1 | `true \| false`, then `printf "status=%s pipe=%s\n" "$STARSHIP_CMD_STATUS" "${STARSHIP_PIPE_STATUS[*]}"` | Prompt ended in `code=1>` and the check printed `status=1 pipe=0 1`. The directory did not fold to `~`. |
| atuin 18.29.0 | `echo AGAIN1362 >> replay.log`, Ctrl+R, type `AGAIN1362`, Enter | Search displayed the command. The file contained one line before and after selection, even after a second Enter. Expected two lines. |

With `enter_accept = true`, Atuin failed to replay in two fresh sessions
initialized at the prompt and in a third initialized from `~/.niubashrc`.
All three reported 13 unapplied key bindings. History contained the original
command with exit 0. In the rc session, selecting the same item with
`ATUIN_SHELL=bash atuin search -i 2>picked.txt` returned 0 and wrote
`__atuin_accept__:echo AGAIN1362 >> replay.log\n`. The warnings alone do not
establish why replay failed.

In the Starship session `[[ "$HOME" = "$PWD" ]]` was false before and after
initialization. A separate `niu.exe --norc -c` probe showed `C:/…` and
`/c/…` respectively. Direct `starship.exe prompt --status=7` outside niu
also omitted `~` and matched the same command through niu byte for byte
under the temporary profile. This does not establish behavior in a real
user profile.

## Separate streams

Run each block below as a single argument to `niu.exe --norc -i -c` with
stdin from the null device and both streams piped. `\n` denotes LF, `H` the temporary
home and `D` the rendered directory (last three components, four literal
backslashes per separator in the captured Starship output). `J` is exactly
the following pair of lines, each ending in LF, with a variable process ID.

```text
niu: cannot set terminal process group (<pid>): Inappropriate ioctl for device
niu: no job control in this shell
```

| Tool | Command block | stdout | stderr | Exit |
| --- | --- | --- | --- | ---: |
| mise 2026.12.18 | M | `enter=inside\nleave=unset\n` | J | 0 |
| atuin 18.29.0 | A | `echo niu1362 exit=0\n` | J | 0 |
| zoxide 0.11.0 | Z | `H\demo\njump=demo\n` | J | 0 |
| starship 1.28.1 | S | `status=1 pipe=0 1 ps1=D code=1> \nD code=7> ` | J | 0 |

Use the official Windows x64 ZIPs for these tags (MSVC for Atuin, zoxide
and Starship). All five archives matched their GitHub release SHA-256
digests. Use a fresh working directory as HOME and USERPROFILE for each
probe and isolate the child environment as in the script below, substituting
the tool directory on PATH. Create `demo` and a private `_ZO_DATA_DIR`.
Set `MISE_OFFLINE=1`, write `[env]` followed by `NIU1362 = "inside"` on a
new line in `demo/mise.toml` and run `mise.exe trust H\demo\mise.toml` first
(empty stdout, `mise trusted H\demo\n` on stderr, exit 0). For A omit the
rc and `enter_accept` setting. Set `STARSHIP_CONFIG` to a file containing

```toml
add_newline = false
format = "$directory$status> "
[directory]
format = "$path"
[status]
disabled = false
format = " code=$status"
```

```bash
# M
eval "$(mise activate bash)" &&
cd demo && printf 'enter=%s\n' "${NIU1362-unset}" &&
cd .. && printf 'leave=%s\n' "${NIU1362-unset}"

# A
eval "$(atuin init bash)" &&
atuin history list --cmd-only &&
__atuin_preexec 'echo niu1362' && test -n "$ATUIN_HISTORY_ID" &&
__atuin_precmd && test -z "$ATUIN_HISTORY_ID" || exit 1
sleep 1
atuin history list --format '{command} exit={exit}'

# Z
eval "$(zoxide init bash)" &&
eval "$PROMPT_COMMAND" &&
zoxide add "$HOME/demo" && zoxide query emo &&
z emo && printf 'jump=%s\n' "${PWD##*/}"

# S
eval "$(starship init bash)" || exit 1
true | false
starship_precmd
printf 'status=%s pipe=%s ps1=%s\n' "$STARSHIP_CMD_STATUS" "${STARSHIP_PIPE_STATUS[*]}" "$PS1"
starship prompt --status=7
```

## Standalone Atuin replay check

Save as `accept1362.py` and run `python accept1362.py PATH_TO_NIU.EXE PATH_TO_ATUIN.EXE`
with the extracted bundle intact and pywinpty 3.1.2 available. The probe
uses a disposable rc and fixed waits. Failure to see GLOBAL or the control
result is inconclusive. On Python 3.15.3 the control passed, the shell exited
0 and the probe exited 1 with `AGAIN1362\n` on both reads.

```python
import os, sys, tempfile, threading, time
from pathlib import Path
from winpty import PtyProcess

niu, atuin = (Path(arg).resolve(strict=True) for arg in sys.argv[1:])
assert os.name == "nt"
with tempfile.TemporaryDirectory() as tmp:
    h = Path(tmp)
    env = {k: os.environ[k] for k in ("SystemRoot", "WINDIR", "COMSPEC", "PATHEXT",
                                      "OS", "PROCESSOR_ARCHITECTURE")}
    env.update(HOME=tmp, USERPROFILE=tmp, USER="tester", USERNAME="tester",
               TERM="xterm-256color", PATH=os.pathsep.join(map(str, [
                   atuin.parent, niu.parent, niu.parent / "winuxcmd/bin",
                   niu.parent / "winuxcmd/usr/bin", Path(env["SystemRoot"]) / "System32"])))
    for k in ("TEMP", "TMP", "APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "XDG_DATA_HOME",
              "XDG_CACHE_HOME", "XDG_STATE_HOME", "ATUIN_CONFIG_DIR", "ATUIN_DATA_DIR"):
        (h / k).mkdir()
        env[k] = str(h / k)
    (h / "ATUIN_CONFIG_DIR/config.toml").write_text(
        "auto_sync = false\nupdate_check = false\nenter_accept = true\n")
    (h / ".niubashrc").write_text('eval "$(atuin init bash)"\n')
    p = PtyProcess.spawn([str(niu), "-i"], cwd=tmp, env=env, dimensions=(30, 150), backend="0")
    chunks = []
    def drain():
        try:
            while data := p.read():
                chunks.append(data)
        except EOFError:
            pass
    reader = threading.Thread(target=drain, daemon=True)
    reader.start()
    def send(keys, seconds):
        p.write(keys)
        time.sleep(seconds)
    try:
        time.sleep(5)
        send("echo AGAIN1362 >> replay.log\r", 2)
        log = h / "replay.log"
        assert log.read_bytes() == b"AGAIN1362\n"
        chunks.clear()
        send("\x12", 1.5)
        send("AGAIN1362", 1)
        assert "GLOBAL" in "".join(chunks), "Search UI not confirmed"
        send("\r", 3)
        after = log.read_bytes()
        print("after selection", after)
        send("\r", 2)
        second = log.read_bytes()
        print("after second Enter", second)
        send("ATUIN_SHELL=bash atuin search -i 2>picked.txt\r", 1.5)
        send("AGAIN1362", 1)
        send("\r", 2)
        control = (h / "picked.txt").read_bytes()
        print("control", control)
        send("exit 0\r", 1)
        print("shell exit", p.exitstatus)
        assert control == b"__atuin_accept__:echo AGAIN1362 >> replay.log\n"
        assert p.exitstatus == 0
        if after != b"AGAIN1362\n" * 2 or second != after:
            sys.exit("Ctrl+R did not replay the selected command exactly once")
    finally:
        p.close(force=True)
```
