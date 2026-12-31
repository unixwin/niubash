# C55 · niubash prompt rendering and continuation

**208 fresh cases · 173 MATCH · 35 DIVERGENCE.** The `--noediting` reader diverged in 11 of 12 PS2 cases. It printed `> ` even when PS2 was empty or customized, ran a prompt hook between physical lines and could expand PS2 before a continuation was needed. With editing enabled, the literal, colored and multiline secondary prompts in this battery rendered like the reference. A stateful PS2 still behaved differently.

**UNCALIBRATED GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu)** at `/bin/bash` is the reference for every verdict, count, example and reduction below. Editing cases use the GNU Readline embedded in that executable. Its numeric `rl_readline_version` was `0x0802` and its string `rl_library_version` was `8.1`. Both values came from the running executable. The discrepancy is preserved throughout. There was no separate calibration or documentation oracle.

| Surface | Cases | MATCH | DIVERGENCE |
|---|---:|---:|---:|
| Non-interactive `-c` | 36 | 34 | 2 |
| Non-interactive `-s` | 4 | 4 | 0 |
| PTY with `--noediting` | 112 | 90 | 22 |
| PTY with editing | 56 | 45 | 11 |
| **Total** | **208** | **173** | **35** |

**What MATCH means.** It describes the tested behavior under the comparison rules below. All 208 process statuses agreed. For the 40 non-interactive cases, 38 agreed byte for byte on both output streams. None of the 168 full PTY transcripts were byte-identical. Both descriptor streams also differed in every PTY pair. Niubash prints a welcome line, the editors use different repaint protocols, and Bash prints `exit` on shutdown. D08 tests prompt routing explicitly. All raw comparisons remain available alongside the verdicts.

**Repeatability.** A [second full run](c55-niu-prompt-battery/repeat-results.jsonl) reproduced every verdict. Only the tested views for N18, P08 and P14–P16 changed between runs, all clock displays. The repeat and the 32 reduced pairs are excluded from the 208-case totals.

[Inputs](c55-niu-prompt-battery/cases.jsonl) · [Paired captures](c55-niu-prompt-battery/results.jsonl) · [Reduced inputs](c55-niu-prompt-battery/reductions.jsonl) · [Reduced captures](c55-niu-prompt-battery/reduced-results.jsonl) · [Build and environment](c55-niu-prompt-battery/environment.json)

## What changed on screen

### PS2 and hook timing

* **Custom continuation text.** With `PS1=p; PS2=s` and a line ending in a backslash, niubash printed `> ` and Bash printed `s` in the plain reader (R15). The same difference survived a quote, a trailing pipe, an if block and a here document (R29–R32). A deliberately empty PS2 also produced `> ` (R16). Setting PS2 to `> ` made the simple continuation match (C06). The corresponding editing probes S01, S03, S04, S07 and S11 all showed the requested secondary text. S04 differed later, after the pipeline finished.
* **When expansion happens.** R14 and R18 require no typed command. A PS2 substitution writing `x` to stderr already produced output before the first niubash primary prompt in both readers. Bash showed only `p`. In C10, the first `echo "$n"` printed `1` in niubash and `0` in Bash. In S23, two continuations displayed `1> `, `1> ` versus `1> `, `2> `. S26 shows the stderr effect on each actual continuation in Bash.
* **Extra work between lines.** With a hook printing `h`, niubash emitted another `h` before the plain secondary prompt (R17). A PS1 arithmetic increment went from `1` to `3` across a continued command, versus `1` to `2` (R20). These observations are consistent with the plain reader running the prompt cycle on each physical line. The ordinary hook cases H01–H20 all agreed, including sparse indexed arrays, replacement, self-removal and status preservation. D07 also agreed with editing enabled.

### Escape expansion and dynamic prompts

* P02–P09 matched on `\u`, `\h`, `\H`, `\w`, `\W`, `\$`, `\t` and `\d`. P23 rendered `agent@7bc8871d337f:~$ ` on both. The host name has no dot, so these executions cannot distinguish short-name truncation from full-name rendering. The effective UID was 1000. The root sigil was outside this run. P29–P34 covered directory changes, spaces, a logical symlink, the filesystem root and trimming.
* The command counter `\#` in a non-interactive `@P` expansion produced `2` versus `0` (N16). At the first interactive prompt it produced `2` versus `1`. Both readers then showed `2` and `3` after the submitted commands (P24, D05). The history counter `\!` stayed at `1` in both niubash readers while Bash advanced to `2` and `3` (P25, D06). The combined secondary in S24 showed `1:2> ` versus `1:1> `. The initial counter values include the test rc and its synchronization command.
* F15 returned a literal `\u` from a prompt function. The resulting niubash bytes were `15 75` in hex, compared with `5c 75` in Bash. R10 removes the function and retains that byte difference. Reassignment, nested functions, status, local substitution effects, newline stripping and toggling `promptvars` agreed in the other F cases. F16 went from `~:q:X` to `~:$v:$(f)` and back on both sides.
* N02, R01 and R02 show inherited PS1 and PS2 values surviving `-c` in niubash and expanding to empty strings in Bash. P36, P37 and P39 show niubash falling back to its styled `agent@winhost ~ % ` prompt on unset or empty PS1, where Bash showed nothing. This fallback is intentional in the checked-out [prompt selection code](../crates/niubash-runtime/src/shell.rs#L3428).
* **Startup policy matters.** P38 and P40 include the system `/etc/bash.bashrc`, which assigns PS1 on this Debian host before the custom rc. With the system file’s guard variables `SUDO_USER` and `SUDO_PS1` set to fixture strings, D04 preserved `env> ` in both shells. P38 consequently measures a system-startup difference. P40 is the local default, with no claim about a stock upstream build.
* D08 and R28 isolate the descriptor choice. In plain mode the same letter `p` was on fd 1 in niubash and fd 2 in Bash. This distinction matters when redirecting output.

### Non-printing spans, wrapping and multiline prompts

* All M cases agreed on plain prompt bytes, including literal and decoded newlines, empty and unmatched markers, SGR and OSC. For example, M09 produced `\x1b[31mred\x1b[0m ` with no bracket markers. W02 adds editing to a marked color prompt. At 16 columns both editors went from row 2 column 9 to row 1 column 4 on Ctrl+A, then back to row 2 column 9 on Ctrl+E.
* In W03, omitting the non-printing markers around SGR moved Ctrl+A to column 4 versus 16. Conversely, marking printable text as invisible in W21 left Ctrl+E at column 5 versus 2. These are deliberate misuse controls. W04 covered a marked OSC title. W14 and W15 covered a wide character and a combining accent. W16–W20 covered multiline primaries. W23 and W24 exercised wrapping during a continuation.
* **Right margin.** W09, W10 and W11 ended one cell before, exactly at and one cell beyond a 16-column boundary. Only W10 diverged. Both editors reached row 2 column 1 before Enter. Niubash then left an extra blank row, with the next prompt on row 4 versus 3. D02 reproduced this with no color, and R24 reduced it to `PS1=p` plus `:` in a two-column terminal.
* **Two differences have other triggers.** S04 produced the requested PS2, then put PS1 on a new row after unterminated output. R11 needs only `printf x`. D03 matched when output ended with a newline. W06 inserted `!` and triggered a history diagnostic. The distinguishing text is the `niu:` versus `bash:` prefix (R23). Inserting `x` instead matched (D01). W06 supplies no evidence of a width error.

## Measurement and reproduction

The tested tree is `unixwin/niubash` at `9432a81c366baecc0e9d732aca37cac77cfb7b69`, the verified `origin/main` tip when the branch was created. The initial sibling Rubash checkout differed from the release pin. I built clean, isolated sibling checkouts with Rubash `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` and the lockfile's Ruline `ff34aee5504e490842b813bab2f2c32570d76610`. Only that pinned build supplied report observations. `cargo build --locked --bin niu` succeeded with Rust 1.101.0. The binary identified itself as Niubash 1.5.10 with Rubash `ae6bab4bb7b3`. Binary hashes, package versions and the system rc hash are in the environment record. The results apply to Linux x86_64 on Debian 13.

The [driver](c55-niu-prompt-battery/battery.py) gave each process a fresh home at the same path within its pair, starting there with `LC_ALL=C.UTF-8`, `TZ=UTC0`, `HISTFILE=/dev/null`, `TERM=xterm-256color` and a small explicit environment. The primary recordings ran from 13:56:03 to 13:58:02 UTC on 2026-12-31 according to the execution host. Time-sensitive pairs were kept only if both processes ran within the same wall-clock second. No timestamps, paths, control bytes or user names were substituted in captures.

* **command / stdin** use `--noprofile --norc` with `-c` or `-s` and pipes. The driver compares stdout, stderr and status exactly. Prompt transforms such as `${v@P}` test explicit decoding without requiring a REPL.
* **plain / edit** use a newly allocated controlling PTY, all three descriptors on its slave, 24 rows and the specified number of columns. Both shells get `--noprofile --rcfile <fixture> -i`. Plain adds `--noediting` and disables kernel input echo. The fixture's final `printf '\033[2J\033[H'` clears the screen and moves home. This marks the boundary after startup. Each key chunk is followed by a quiet interval. The driver waits for niubash's synchronized redraw and Bash's return to noncanonical mode when editing. It answers cursor-position requests using the current terminal state. The final `exit 0` is a harness action, so the PTY process status tests termination. Cases that inspect prior command status do so inside the prompt or the next command.
* **plain** compares the merged bytes after the marker and after each submitted chunk, including command output, spacing, ANSI bytes and terminal newline translation. It excludes the final exit transaction. D08 and R28 instead compare the prompt by descriptor after the marker, removing Bash's closing `exit\n`. Both rules include status.
* **edit** compares the [terminal model](c55-niu-prompt-battery/terminal.py) after startup and every user chunk, plus status. It checks visible text, one-based cursor coordinates and deferred wrap. Trailing blank cells and empty bottom rows are omitted. Styling, OSC metadata, cursor visibility and the intermediate repaint sequence are outside this screen verdict. The model handles the controls seen here, combining marks and East Asian wide cells. It is a limited terminal model. The exact bytes allow independent review.
* **Capture** uses Python `openpty`, `fork`, `login_tty`, `select` and reads through slave closure. The PTY master is the source of `pty`. In the same run, `strace -f` records `write` and `writev` to the slave. `stdout` and `stderr` preserve successful bytes by syscall descriptor before terminal processing, including descendants. A shell redirection can change what an fd targets. Pipes and ordinary files are excluded. Every traced terminal write was reconciled in order with the master bytes, allowing LF to CRLF translation. Unaccounted data aborts capture.
* **Evidence** uses one JSON object per line, keyed by ID. Each record carries the complete UNCALIBRATED version label, the paired raw observations, exact equality by channel, the tested views and verdict. Recover bytes with `value.encode("utf-8", "surrogateescape")` after JSON decoding. `events` uses half-open byte offsets into `pty`, exact input chunks and terminal replies. The [verifier](c55-niu-prompt-battery/verify.py) replays the screen states, checks frame boundaries, recomputes verdicts and checks reduction coverage.

Run the following from the repository root with the pinned sibling Rubash checkout, Linux PTYs, Python 3.12, `cc` and `strace` available. The version helper uses a separate Bash invocation to read the embedded Readline symbols. It is absent from every test invocation. Output paths for new runs must be unused.

```sh
cargo build --locked --bin niu
d=cloud-reports/c55-niu-prompt-battery
python3 "$d/verify.py"
python3 "$d/verify.py" W10 R24
run=$(mktemp -d)
python3 "$d/battery.py" target/debug/niu "$d/cases.jsonl" "$run/all.jsonl"
python3 "$d/battery.py" target/debug/niu "$d/reductions.jsonl" "$run/small.jsonl"
python3 "$d/battery.py" target/debug/niu "$d/cases.jsonl" "$run/one.jsonl" S23
```

## Reduced reproductions

Each of the 35 divergent primary cases maps to a replay below. The 32 reductions are excluded from the primary totals. I removed unrelated commands, substitutions, decorations and extra edits, shortening the terminal width where it helped. The criterion was retaining the observed symptom with a small runnable input. These manual reductions may admit further byte-level simplification.

Each row shows the first differing observation from the replay. Quotes use Python string notation. Screen lists omit trailing blank cells. R06, R07 and R09 omit color codes here for legibility. The full bytes remain in the captures. A dot between key chunks indicates a wait. `↵` sends CR, `^A` sends Ctrl+A and `^E` sends Ctrl+E. The driver appends the final exit command. For edit rows the number after the mode gives the width in columns. The Readline pair gives the numeric and string version fields, respectively.

| ID | Covers | Mode | Source or rc | Keys | niubash | GNU Bash | Verdict and reference |
|---|---|---|---|---|---|---|---|
| R01 | N02 | command | env `PS1=x` · `echo "$PS1"` | — | `'x\n'` | `'\n'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R02 | N02 | command | env `PS2=x` · `echo "$PS2"` | — | `'x\n'` | `'\n'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R03 | N16 | command | env `x='\#'` · `echo "${x@P}"` | — | `'2\n'` | `'0\n'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R04 | P24, P26 | plain | `PS1='\#'` | — | `'2'` | `'1'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R05 | P25, P26, P27 | plain | `PS1='\!'` | `:↵` | `'1'` | `'2'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R06 | P36 | plain | `unset PS1` | — | `'agent@winhost ~ % '` | `''` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R07 | P37, P39 | plain | `PS1=` | — | `'agent@winhost ~ % '` | `''` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R08 | P38 | plain | env `PS1=x` · `(empty rc)` | — | `'x'` | `'agent@7bc8871d337f:~$ '` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R09 | P40 | plain | `(empty rc)` | — | `'agent@winhost ~ % '` | `'agent@7bc8871d337f:~$ '` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R10 | F15 | plain | `PS1='$(echo "\\u")'` | — | `'\x15u'` | `'\\u'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R11 | S04 | edit 60 | `PS1=p` | `printf x↵` | `['pprintf x', 'x', 'p']` | `['pprintf x', 'xp']` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| R12 | S23 | edit 60 | `PS1=p; PS2='$((++n))'` | `: '↵` · `↵` · `'↵` | `["p: '", '1', '1']` | `["p: '", '1', '2']` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| R13 | S24 | edit 60 | `PS1=p; PS2='\#'` | `: '↵` · `'↵` | `["p: '", '2']` | `["p: '", '1']` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| R14 | S26 | edit 60 | `PS1=p; PS2='$(echo x >&2)'` | — | `['x', 'p']` | `['p']` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| R15 | C02 | plain | `PS1=p; PS2=s` | `\↵` · `:↵` | `'> '` | `'s'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R16 | C07 | plain | `PS1=p; PS2=` | `\↵` · `:↵` | `'> '` | `''` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R17 | C08 | plain | `PS1=p; PS2='> '; PROMPT_COMMAND='echo h'` | `\↵` · `:↵` | `'h\r\n> '` | `'> '` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R18 | C09 | plain | `PS1=p; PS2='$(echo x >&2)'` | — | `'x\r\np'` | `'p'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R19 | C10 | plain | `PS1=p; PS2='$((++n))'` | `echo $n↵` | `'1\r\np'` | `'\r\np'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R20 | C11 | plain | `PS1='$((++n))'; PS2='> '` | `\↵` · `:↵` | `'3'` | `'2'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R21 | C12 | plain | `PS1=p; PS2='$?'` | `\↵` · `:↵` | `'> '` | `'0'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R22 | W03 | edit 6 | `PS1='\e[0mp'` | `: a` · `^A` · `↵` | `row 1 col 2` | `row 1 col 6` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| R23 | W06 | edit 60 | `PS1=p` | `!x↵` | `['p!x', 'niu: !x: event not found', 'p']` | `['p!x', 'bash: !x: event not found', 'p']` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| R24 | W10, D02 | edit 2 | `PS1=p` | `:↵` | `['p:', '', 'p']` | `['p:', 'p']` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| R25 | W21 | edit 3 | `PS1='\[x\]p'` | `: a` · `^A` · `^E` · `↵` | `row 2 col 3` | `row 2 col 2` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| R26 | D05 | edit 60 | `PS1='\#'` | — | `['2']` | `['1']` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| R27 | D06 | edit 60 | `PS1='\!'` | `:↵` | `['1:', '1']` | `['1:', '2']` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| R28 | D08 | plain | `PS1=p` | — | `fd 1 'p' / fd 2 ''` | `fd 1 '' / fd 2 'p'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R29 | C01 | plain | `PS1=p; PS2=s` | `: '↵` · `'↵` | `'> '` | `'s'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R30 | C03 | plain | `PS1=p; PS2=s` | `:\|↵` · `:↵` | `'> '` | `'s'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R31 | C04 | plain | `PS1=p; PS2=s` | `if :;then↵` · `:;fi↵` | `'> '` | `'s'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |
| R32 | C05 | plain | `PS1=p; PS2=s` | `: <<x↵` · `x↵` | `'> '` | `'s'` | DIVERGENCE · UNCALIBRATED GNU Bash 5.2.37(1)-release |

## Case index

Status lists niubash first and Bash second. The ID in each row is the lookup key in the input and result files. The reduction column maps each difference to the smaller probes above. Only primary cases count toward the totals.

### Non-interactive variables and prompt transforms

40 cases · 38 MATCH · 2 DIVERGENCE

| ID | Probe | Mode | Status | Verdict | Reduction | Reference |
|---|---|---|---|---|---|---|
| N01 | Fresh prompt variable presence | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N02 | Inherited primary and secondary | command | 0 / 0 | DIVERGENCE | R01, R02 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N03 | Inherited hook stays idle | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N04 | Literal PS1 storage | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N05 | No prompt substitution on assignment | command | 1 / 1 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N06 | No implicit prompt before stdin commands | stdin | 7 / 7 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N07 | No implicit secondary in piped quote | stdin | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N08 | No prompt in a piped here document | stdin | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N09 | PS2 assigned after startup | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N10 | Prompt transform / Account name | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N11 | Prompt transform / Short hostname | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N12 | Prompt transform / Full hostname | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N13 | Prompt transform / Home abbreviation | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N14 | Prompt transform / Home basename | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N15 | Prompt transform / Privilege sigil | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N16 | Prompt transform / Command index | command | 0 / 0 | DIVERGENCE | R03 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N17 | Prompt transform / History index | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N18 | Prompt transform / Time with seconds | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N19 | Prompt transform / Weekday and date | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N20 | Prompt transform / Escaped slash before user | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N21 | Prompt transform / Escaped sigils | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N22 | Prompt transform / Invisible markers around SGR | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N23 | Prompt transform / Multiline decoding | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N24 | Prompt transform / Octal escape and bell | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N25 | Prompt transform / Adjacent octal and literal digits | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N26 | Prompt transform / Unknown escape | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N27 | Prompt transform / Trailing slash | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N28 | Prompt transform / Full date template | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N29 | Prompt transform / Literal printable ignore group | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N30 | Prompt transform / Job count | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N31 | Prompt transform after cd | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N32 | Trimmed transform | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N33 | Prompt transform with function | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N34 | Read last status in transform | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N35 | Disabled promptvars in transform | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N36 | Mutating expansion in transform | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N37 | Indexed prompt transform | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N38 | Prompt transform does not run hook | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N39 | Transform preserves function stderr | command | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| N40 | Expand secondary with stdin state | stdin | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |

### Primary escapes, paths and startup

40 cases · 31 MATCH · 9 DIVERGENCE

| ID | Probe | Mode | Status | Verdict | Reduction | Reference |
|---|---|---|---|---|---|---|
| P01 | Literal punctuation | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P02 | User escape | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P03 | Hostname prefix | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P04 | Hostname in full | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P05 | Home path | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P06 | Home leaf | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P07 | Effective UID sigil | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P08 | Clock | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P09 | Date | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P10 | Escaped backslash | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P11 | Escaped dollar | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P12 | Escaped hash | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P13 | Escaped bang | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P14 | Twelve hour time | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P15 | AM or PM | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P16 | Minute clock | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P17 | Formatted UTC date | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P18 | Foreground job count | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P19 | Octal punctuation | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P20 | Unknown slash form | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P21 | Unpaired final slash | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P22 | Terminal leaf | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P23 | Compound login prompt | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P24 | Command count on successive lines | plain | 0 / 0 | DIVERGENCE | R04 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P25 | History number on successive lines | plain | 0 / 0 | DIVERGENCE | R05 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P26 | Counters after blank line | plain | 0 / 0 | DIVERGENCE | R04, R05 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P27 | History ignores leading space | plain | 0 / 0 | DIVERGENCE | R05 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P28 | History disabled | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P29 | Home versus descendants | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P30 | Leaf with spaces | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P31 | Logical symlink path | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P32 | Root directory | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P33 | Trim to one directory | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P34 | Trim to two directories | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P35 | Reassign primary at run time | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P36 | Release via unset | plain | 0 / 0 | DIVERGENCE | R06 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P37 | Release via empty value | plain | 0 / 0 | DIVERGENCE | R07 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P38 | Environment claim on entry | plain | 0 / 0 | DIVERGENCE | R08 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P39 | Empty primary at startup | plain | 0 / 0 | DIVERGENCE | R07 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| P40 | Unclaimed default | plain | 0 / 0 | DIVERGENCE | R09 | UNCALIBRATED GNU Bash 5.2.37(1)-release |

### Multiline text and ignore markers

18 cases · 18 MATCH · 0 DIVERGENCE

| ID | Probe | Mode | Status | Verdict | Reduction | Reference |
|---|---|---|---|---|---|---|
| M01 | Escaped line break | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M02 | Literal line break | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M03 | Three lines | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M04 | Empty middle line | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M05 | Final newline | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M06 | Leading newline | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M07 | Return to column one | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M08 | Empty ignore pair | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M09 | Styled visible field | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M10 | OSC title and bell | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M11 | Octal CSI inside spans | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M12 | Two adjacent zero width spans | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M13 | Ignore across lines | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M14 | Literal within ignore pair | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M15 | Unclosed ignore span | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M16 | Closing marker alone | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M17 | Escaped delimiters | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| M18 | Command supplies newline | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |

### PROMPT_COMMAND hooks

20 cases · 20 MATCH · 0 DIVERGENCE

| ID | Probe | Mode | Status | Verdict | Reduction | Reference |
|---|---|---|---|---|---|---|
| H01 | Print prefix each cycle | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H02 | Output on stderr | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H03 | Set primary from hook | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H04 | Counter survives prompt | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H05 | Hook sees prior status | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H06 | Nonzero hook status and next command | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H07 | Preserve failing command status | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H08 | Unset self on first pass | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H09 | Replace self on first pass | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H10 | Turn off from interactive input | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H11 | Chained commands | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H12 | Function hook returning nonzero | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H13 | Hook changes cwd | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H14 | Hook before blank input | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H15 | Hook before comment | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H16 | Ordered array | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H17 | Sparse indices | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H18 | Empty array elements | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H19 | Read status in array | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| H20 | Mutate then render | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |

### Dynamic prompts and functions

20 cases · 19 MATCH · 1 DIVERGENCE

| ID | Probe | Mode | Status | Verdict | Reduction | Reference |
|---|---|---|---|---|---|---|
| F01 | Last status parameter | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F02 | Variable responds to reassignment | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F03 | Fallback word | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F04 | Arithmetic expression | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F05 | Arithmetic increment | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F06 | Function substitution | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F07 | Function arguments | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F08 | Function reads directory | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F09 | Function sees status | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F10 | Function redefinition | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F11 | Subshell isolation | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F12 | Trailing newline stripping | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F13 | Substitution stderr | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F14 | Legacy backticks | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F15 | Substitution prints escape syntax | plain | 0 / 0 | DIVERGENCE | R10 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F16 | Live promptvars toggle | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F17 | Hook and expansion ordering | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F18 | Nested substitution | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F19 | Function mutates prompt outside substitution | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| F20 | Indexed parameter and length | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |

### PS2 with editing

26 cases · 22 MATCH · 4 DIVERGENCE

| ID | Probe | Mode | Status | Verdict | Reduction | Reference |
|---|---|---|---|---|---|---|
| S01 | Single quotes | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S02 | Double quotes | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S03 | Backslash splice | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S04 | Trailing pipe | edit | 0 / 0 | DIVERGENCE | R11 | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S05 | And list | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S06 | Or list | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S07 | If body | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S08 | For body | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S09 | Brace group | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S10 | Command substitution | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S11 | Here document | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S12 | Quoted delimiter | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S13 | Function body | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S14 | Nested arithmetic | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S15 | Subshell | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S16 | Case statement | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S17 | Empty secondary | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S18 | User and directory | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S19 | Variable expansion | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S20 | Color spans | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S21 | Line break in secondary | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S22 | Function expansion | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S23 | Sequence per continuation | edit | 0 / 0 | DIVERGENCE | R12 | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S24 | History and command numbers | edit | 0 / 0 | DIVERGENCE | R13 | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S25 | Hook output during continuation | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| S26 | PS2 side effects on stderr | edit | 0 / 0 | DIVERGENCE | R14 | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |

### PS2 without editing

12 cases · 1 MATCH · 11 DIVERGENCE

| ID | Probe | Mode | Status | Verdict | Reduction | Reference |
|---|---|---|---|---|---|---|
| C01 | Single quotes | plain | 0 / 0 | DIVERGENCE | R29 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| C02 | Backslash splice | plain | 0 / 0 | DIVERGENCE | R15 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| C03 | Trailing pipe | plain | 0 / 0 | DIVERGENCE | R30 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| C04 | If body | plain | 0 / 0 | DIVERGENCE | R31 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| C05 | Here document | plain | 0 / 0 | DIVERGENCE | R32 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| C06 | Unchanged default secondary | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| C07 | Empty secondary | plain | 0 / 0 | DIVERGENCE | R16 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| C08 | Hook cadence with default secondary | plain | 0 / 0 | DIVERGENCE | R17 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| C09 | PS2 stderr with no continuation | plain | 0 / 0 | DIVERGENCE | R18 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| C10 | PS2 arithmetic with no continuation | plain | 0 / 0 | DIVERGENCE | R19 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| C11 | PS1 arithmetic across continuation | plain | 0 / 0 | DIVERGENCE | R20 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| C12 | Secondary status across two lines | plain | 0 / 0 | DIVERGENCE | R21 | UNCALIBRATED GNU Bash 5.2.37(1)-release |

### Width, wrapping and redisplay

24 cases · 20 MATCH · 4 DIVERGENCE

| ID | Probe | Mode | Status | Verdict | Reduction | Reference |
|---|---|---|---|---|---|---|
| W01 | ASCII wrap control | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W02 | SGR with markers | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W03 | SGR without markers | edit | 0 / 0 | DIVERGENCE | R22 | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W04 | OSC title | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W05 | Two invisible pairs | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W06 | Insert across wrap | edit | 0 / 0 | DIVERGENCE | R23 | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W07 | Backspace across wrap | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W08 | Kill wrapped suffix | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W09 | One before margin | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W10 | At right margin | edit | 0 / 0 | DIVERGENCE | R24 | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W11 | One after margin | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W12 | Prompt occupies full row | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W13 | Longer than a row | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W14 | Wide character | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W15 | Combining accent | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W16 | Multiline wrap | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W17 | Styled second line | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W18 | Styled first line | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W19 | Blank middle line | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W20 | Prompt ends with newline | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W21 | Visible text marked invisible | edit | 0 / 0 | DIVERGENCE | R25 | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W22 | Cursor within styled prompt input | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W23 | Continuation wraps | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| W24 | Secondary styles | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |

### Targeted controls and output routing

8 cases · 4 MATCH · 4 DIVERGENCE

| ID | Probe | Mode | Status | Verdict | Reduction | Reference |
|---|---|---|---|---|---|---|
| D01 | Insert plain letter at W06 wrap | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| D02 | Plain prompt at W10 margin | edit | 0 / 0 | DIVERGENCE | R24 | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| D03 | S04 with a terminating newline | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| D04 | Inherited PS1 with system rc override disabled | plain | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release |
| D05 | Command number with editing | edit | 0 / 0 | DIVERGENCE | R26 | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| D06 | History number with editing | edit | 0 / 0 | DIVERGENCE | R27 | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| D07 | Hook calls function before expanded PS1 | edit | 0 / 0 | MATCH | — | UNCALIBRATED GNU Bash 5.2.37(1)-release + GNU Readline 0x0802/8.1 |
| D08 | Primary prompt output descriptor | plain | 0 / 0 | DIVERGENCE | R28 | UNCALIBRATED GNU Bash 5.2.37(1)-release |
