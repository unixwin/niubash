# C59 · Niubash keybindings and Readline integration

**157 MATCH · 43 DIVERGENCE across 200 fresh cases.** The reference for every comparison in this report, including the reductions and repeats, is **UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** from `/bin/bash`. The subject is the Linux debug build of Niubash 1.5.10.

**The most useful reproducer is [R23](c59-niu-keybind-battery/results/R23.json).** After `bind -r '\C-b'`, both shells listed only `\eOD` and `\e[D` for `backward-char`. Typing `q a`, Ctrl-B, `X` and Enter ran `q Xa` in niubash and `q aX` in GNU Bash. The listing agreed even though the key still moved the cursor in niubash. [V25](c59-niu-keybind-battery/results/V25.json) shows a similar split between a mode readback and the next edit.

[Case ledger](#case-ledger) · [Reduced reproductions](#reduced-reproductions) · [Corpus and harness](c59-niu-keybind-battery/) · [Build evidence](c59-niu-keybind-battery/build.txt) · [Run environment](c59-niu-keybind-battery/results/environment.json)

| Surface | Driver | Cases | MATCH | DIVERGENCE |
|---|---|---:|---:|---:|
| Binding queries, display, changes and non-interactive read | `-c` | 49 | 34 | 15 |
| Default Emacs map | PTY | 35 | 33 | 2 |
| Vi commands and switching | PTY | 25 | 23 | 2 |
| History and search | PTY | 24 | 17 | 7 |
| Macro recording and replay | PTY | 13 | 12 | 1 |
| Prefixes and timeouts | PTY | 21 | 16 | 5 |
| Live binding changes, widgets and inputrc | PTY | 25 | 17 | 8 |
| Interactive `read -e` | PTY | 8 | 5 | 3 |
| **Total** | | **200** | **157** | **43** |

Of the 151 PTY pairs, 123 matched on editing behavior and 28 diverged. **None had identical raw terminal streams.** The difference in rendering is visible even on the first prompt. All PTY sessions exited with status 0. The only exit-status disagreement in the battery was B10. Counts refer to probes, and several probes expose the same behavior.

## What changed the outcome

### Reading back a binding and exercising it

- **Removal and replacement.** R07, R08 and R23 left Ctrl-B moving left in niubash after either removal by key or removal by function. Both shells honored a live replacement of a macro with a function and the reverse change (R04–R05). Rebinding DEL to `backward-char` in the rc, written as either `\C-?` or `\x7f`, left the last letter present in niubash and erased it in GNU Bash (R22, R25).
- **Mode selection.** Both switched on `set -o vi` entered at the prompt (V19), switched back to Emacs (V20), and honored vi selection through inputrc (V24). After `bind 'set editing-mode vi'`, both displayed `set editing-mode vi` in V25. Escape, a pause and `x` produced `lampx` in niubash and `lam` in GNU Bash. V22 reproduced the edit without the readback. In vi insertion mode Ctrl-G contributed a literal BEL byte only in GNU Bash, even after removing the Emacs setup from R18.
- **Widgets.** The `bind -x` edits to `READLINE_LINE` and `READLINE_POINT` agreed in R12–R15. In R24 the widget worked on both sides, but niubash omitted the colon between the key and command in `bind -X`. B35 reproduced that output difference outside a terminal. With `$if Bash` in inputrc, R21 selected the else branch in niubash and the first branch in GNU Bash. This tests application identity as well as keybinding behavior.
- **Inside `read -e`.** Movement, transpose, kill/yank, Meta-b and forward delete agreed (I01–I05). The Ctrl-G macro and Ctrl-G backward movement used successfully at the top-level prompt (R01–R02) produced different edits inside `read -e` (I06–I07). In I08, Escape then `x` left the initial `abc` intact in niubash and yielded `ab` in GNU Bash.

### Editing and history

- **Emacs.** Ctrl-W in E10 left `blue-` from `blue-ink` in niubash. GNU Bash removed the entire word. The reduction needs just `-x` as the operand. In E29 the accepted niubash line was `q ab`. The GNU line had a literal tab between `a` and `b` after Ctrl-V then Tab.
- **Reverse search.** In H06, H07 and H20, the selected entry ultimately agreed. Niubash repainted the recalled line after the first Enter and required a second Enter in the test window. GNU Bash executed on the first. With Ctrl-G during search (H08), niubash eventually executed the hit `q pea1` and GNU Bash executed the restored draft `q draft`. Leaving search via Ctrl-E and appending worked on both sides (H09). Changing direction with the rebound Ctrl-T in H22 picked different hits.
- **PageUp and vi search.** B10 reported `history-search-backward` unbound in niubash (status 1) and assigned to `\e[5~` in GNU Bash (status 0). With a typed prefix, default PageUp left `q p` in niubash and recalled `q pea1` in GNU Bash (H14). Explicitly assigning the key made both recall the hit (H24). In vi, writing `/` separately from `pea` succeeded in both shells (H17). Sending `/pea` together produced an empty turn in niubash and the hit in GNU Bash (H21).
- **Macros.** Recording and playing a key that expanded to `fox` gave `foxfox` in niubash and `foxfoxfox` in GNU Bash (M11). A one-byte expansion reproduced it. Write boundaries also mattered on both sides. Recording `ab` in one write then playing once yielded `aba` (M01), while sending `a` and `b` separately yielded `abab` (M13).

### Prefixes and display

- **Timing.** For `j` → `S` and `jk` → `L`, both produced `Sk` after a requested 300 ms gap with a 100 ms timeout and `L` with a 900 ms timeout (P03–P04). With a zero timeout both still produced `L` at the long gap in P05. The measured per-shell gaps are in the [prefix ledger](#prefix-selection-and-timeout).
- **Prefix without a shorter macro.** Ctrl-X then `z` expanded to `G` in both shells at the short gap (P17). At the longer gaps in P09 and P21, niubash produced an empty argument and GNU Bash still expanded the chord. A delayed Escape before `bX` inserted `bX` literally at the tail in niubash and moved back a word before inserting `X` in GNU Bash (P15). Both moved back at the short gap (P18).
- **Overlapping sequences.** With `jk` → `L` and `jkl` → `T`, the reductions of P10 and P20 produced `Ll` in niubash and `T` in GNU Bash, both when split across writes and when sent together. With just the three-letter mapping, both returned `T` (P19).
- **Inventory.** B01, B02, B05 and B28 show extra terminal sequences in niubash. B17–B19 show differences in the function inventory, including `bash-vi-complete`, `execute-named-command` and `export-completions` listed only by niubash. B25 and B38 display `\e` versus `\e\000` for entering vi command mode. Niubash still printed the non-interactive line-editing warning after mode selection in B38–B39.
- **Variables.** B22, B23 and B43 differ on defaults including `convert-meta`, `enable-active-region`, `enable-bracketed-paste` and `history-size`. The timeout assignment in B43 took effect on both sides. B49 isolated the line `set keyseq-timeout 175` and matched.

## How the comparisons were made

The branch started from fetched `origin/main` at `9432a81c366baecc0e9d732aca37cac77cfb7b69`. I ran `cargo build --locked --bin niu` and tested `target/debug/niu` with sibling rubash `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. The lock pins ruline at `ff34aee5504e490842b813bab2f2c32570d76610`. Run metadata records both executable digests and the report-branch HEAD at capture time. No product files changed.

**Reference identification.** All GNU observations came from that exact system Bash executable, Debian package `5.2.37-2+b10`, including its embedded editor. Its ELF data has numeric `rl_readline_version` equal to `0x0802` and a separate `rl_library_version` string of `8.1`. [Build evidence](c59-niu-keybind-battery/build.txt) records both. The comparison uses the Bash version and binary digest throughout. No standalone Readline library, manual, or calibrated upstream build supplied verdicts.

**Isolation.** Each side of each case used a fresh process and temporary working directory, HOME, history file and INPUTRC. The file was empty unless the case supplied content. The environment in [environment.json](c59-niu-keybind-battery/results/environment.json) sets `TERM=xterm` and `LC_ALL=C.UTF-8`. The CLI ran `--noprofile --norc -c SCRIPT probe` with stdin connected to `/dev/null`. Both sides received the same `$0`. The PTY ran `--noprofile --rcfile RC -i` on a 40-row, 120-column controlling terminal. The common rc defines prompt sentinels and `q`, which prints its joined arguments in angle brackets. Setup lines follow that fixture. History seeds are typed turns.

**Capture.** [harness.py](c59-niu-keybind-battery/harness.py) forks a PTY and records the master through EOF, answering cursor queries with a fixed row 10, column 1. In the same session, `strace` follows successful `write` and `writev` calls from the process tree on terminal descriptors 1 and 2. It excludes writes to internal pipes such as V25's `grep` input. The offline audit reassembles writes and checks every byte against the master, permitting the terminal to insert CR before LF. The primary PTYs emitted 135,336 bytes for niubash and 15,952 for GNU Bash.

**Verdicts.** Non-interactive MATCH requires identical stdout, stderr and status, including warning text and order within each stream. PTY MATCH requires identical saved history bytes, command replies in order, turns requiring a second CR, and exit status. This includes differences in whitespace that `q` alone would hide. After an accept, the driver takes the reply between the last bracketed-paste disable and the next enable, removing GNU Bash's single framing CR. For `read -e` it takes the delimited `q` reply immediately before the next enable. On a missing prompt with no new enable after 1,800 ms it records the turn and sends one additional CR. It ends with `exit`. Any difference on the compared fields is a DIVERGENCE.

Prompts, banners, cursor motion, bells during editing and repaint styles are available in the raw channels. They do not decide the functional PTY verdict. The status field records the process exit status. The observations apply to this Linux terminal, locale, write grouping and timing. Tracing and scheduling can affect latency. They do not establish a universal timeout threshold or Windows behavior.

**Reductions and checks.** I reduced setup, seed history, operands, chords or follow-up commands while retaining the feature and a visible witness. An atomic query, a required mode selection, or a minimal word-boundary or timing probe can remain unchanged. These are focused reproducers without a claim of globally shortest byte length. All 43 paired [reductions](c59-niu-keybind-battery/reduced/) reproduced the same differing fields as their original cases. A separate [repeat](c59-niu-keybind-battery/repeat/) with two workers instead of four covered all P cases plus H06–H08, H17, H20–H22, M01, M11, M13, V22 and V25. All 33 repeats preserved the compared values for each shell. Neither set adds to the primary total.

## Reproduction and evidence format

From the niubash root with the sibling rubash checkout available, use Linux, Cargo, Python 3.12 and `/usr/bin/strace` with permission to trace child processes. Use fresh output directories to keep the recorded data intact.

```sh
cargo build --locked --bin niu
cd cloud-reports/c59-niu-keybind-battery
python3 -B audit.py
out=$(mktemp -d)
python3 -B run.py "$out/results" -j 4
python3 -B minima.py "$out/reduced" -j 4
python3 -B run.py "$out/repeat" P H06 H07 H08 H17 H20 H21 H22 M01 M11 M13 V22 V25 -j 2
python3 -B audit.py "$out/results" "$out/reduced" "$out/repeat"
```

For a single case use `python3 -B run.py "$out/one" R23` or `python3 -B minima.py "$out/small" R23`. [cases.py](c59-niu-keybind-battery/cases.py) defines the stimuli. [minima.py](c59-niu-keybind-battery/minima.py) gives the reduction rationale for each difference. [audit.py](c59-niu-keybind-battery/audit.py) checks the recorded verdicts, input timing, recovery, replies, byte accounting and repeat agreement. [ledger.py](c59-niu-keybind-battery/ledger.py) renders the tables below from the audited files.

Each JSON file includes the case, exact UNCALIBRATED reference, verdict and differing fields. Both `niu` and `gnu` store `stdout`, `stderr` and `status`. For PTYs, `pty` is the complete master stream and `writes` is the ordered list of descriptor and byte count pairs. Each `input` entry holds elapsed milliseconds, current master byte offset, event kind and bytes sent. `turns` stores the intended chunks and delays. Timing gaps in the tables are elapsed times between input events, including scheduling delay.

Output and input byte strings use a one-to-one Latin-1 mapping in ASCII-escaped JSON. Recover bytes after JSON parsing with `.encode("latin1")`. For example, this prints a lossless hex view of a recorded terminal stream without sending terminal controls to the display.

```sh
python3 -c 'import json; print(json.load(open("results/R23.json"))["niu"]["pty"].encode("latin1").hex())'
```

## Case ledger

Each ID opens both raw captures and the exact stimulus. The non-interactive columns show stdout bytes / stderr bytes / exit status. The PTY columns show the final command reply without its line ending, with an earlier readback where useful. ∅ means no reply. The marker + CR records a second Enter. Prefix rows also show observed gaps between writes after the initial text, rounded to 0.1 ms. The verdict uses all compared fields, including earlier turns and history whitespace.

### Non-interactive bind and read

| Case | Probe | niu | GNU | Verdict | Reference |
|---|---|---|---|---|---|
| [B01](c59-niu-keybind-battery/results/B01.json) | query beginning-of-line | 70/55/0 | 61/55/0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B02](c59-niu-keybind-battery/results/B02.json) | query end-of-line | 64/55/0 | 55/55/0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B03](c59-niu-keybind-battery/results/B03.json) | query backward-char | 57/55/0 | 57/55/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B04](c59-niu-keybind-battery/results/B04.json) | query forward-char | 56/55/0 | 56/55/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B05](c59-niu-keybind-battery/results/B05.json) | query backward-word | 81/55/0 | 62/55/0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B06](c59-niu-keybind-battery/results/B06.json) | query delete-char | 48/55/0 | 48/55/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B07](c59-niu-keybind-battery/results/B07.json) | query yank | 32/55/0 | 32/55/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B08](c59-niu-keybind-battery/results/B08.json) | query undo | 44/55/0 | 44/55/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B09](c59-niu-keybind-battery/results/B09.json) | query reverse-search-history | 50/55/0 | 50/55/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B10](c59-niu-keybind-battery/results/B10.json) | query history-search-backward | 50/55/1 | 52/55/0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B11](c59-niu-keybind-battery/results/B11.json) | query history-substring-search-forward | 59/55/1 | 59/55/1 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B12](c59-niu-keybind-battery/results/B12.json) | query start-kbd-macro | 44/55/0 | 44/55/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B13](c59-niu-keybind-battery/results/B13.json) | query end-kbd-macro | 42/55/0 | 42/55/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B14](c59-niu-keybind-battery/results/B14.json) | query call-last-kbd-macro | 48/55/0 | 48/55/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B15](c59-niu-keybind-battery/results/B15.json) | query vi-movement-mode | 43/55/1 | 43/55/1 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B16](c59-niu-keybind-battery/results/B16.json) | query no-such-editor-action | 0/123/1 | 0/123/1 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B17](c59-niu-keybind-battery/results/B17.json) | re-readable functions | 11689/55/0 | 11418/55/0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B18](c59-niu-keybind-battery/results/B18.json) | human-readable functions | 7790/55/0 | 7594/55/0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B19](c59-niu-keybind-battery/results/B19.json) | function names | 3013/55/0 | 2955/55/0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B20](c59-niu-keybind-battery/results/B20.json) | re-readable macros | 0/55/0 | 0/55/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B21](c59-niu-keybind-battery/results/B21.json) | human-readable macros | 0/55/0 | 0/55/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B22](c59-niu-keybind-battery/results/B22.json) | re-readable variables | 1288/55/0 | 1233/55/0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B23](c59-niu-keybind-battery/results/B23.json) | human-readable variables | 1672/55/0 | 1601/55/0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B24](c59-niu-keybind-battery/results/B24.json) | initial shell commands | 0/55/0 | 0/55/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B25](c59-niu-keybind-battery/results/B25.json) | vi insertion map | 42/55/0 | 46/55/0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B26](c59-niu-keybind-battery/results/B26.json) | vi command alias | 42/55/0 | 42/55/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B27](c59-niu-keybind-battery/results/B27.json) | Emacs control-X submap | 40/55/0 | 40/55/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B28](c59-niu-keybind-battery/results/B28.json) | Emacs Meta submap | 71/55/0 | 56/55/0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B29](c59-niu-keybind-battery/results/B29.json) | invalid map | 0/106/1 | 0/106/1 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B30](c59-niu-keybind-battery/results/B30.json) | unbind function | 31/110/1 | 31/110/1 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B31](c59-niu-keybind-battery/results/B31.json) | unbind key | 31/110/1 | 31/110/1 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B32](c59-niu-keybind-battery/results/B32.json) | remove one of two invocations | 32/165/0 | 32/165/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B33](c59-niu-keybind-battery/results/B33.json) | overwrite function with macro | 45/165/0 | 45/165/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B34](c59-niu-keybind-battery/results/B34.json) | print escaped macro | 21/110/0 | 21/110/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B35](c59-niu-keybind-battery/results/B35.json) | replace shell command | 17/165/0 | 18/165/0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B36](c59-niu-keybind-battery/results/B36.json) | remove shell command | 0/165/0 | 0/165/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B37](c59-niu-keybind-battery/results/B37.json) | isolate Emacs from vi | 32/110/0 | 32/110/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B38](c59-niu-keybind-battery/results/B38.json) | select vi and query default map | 42/55/0 | 46/0/0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B39](c59-niu-keybind-battery/results/B39.json) | switch back from vi | 32/55/0 | 32/0/0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B40](c59-niu-keybind-battery/results/B40.json) | unknown function on assignment | 0/55/0 | 0/55/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B41](c59-niu-keybind-battery/results/B41.json) | load macro via file | 13/110/0 | 13/110/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B42](c59-niu-keybind-battery/results/B42.json) | load comment and function via file | 37/110/0 | 37/110/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B43](c59-niu-keybind-battery/results/B43.json) | variable change and dump | 1288/110/0 | 1233/110/0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B44](c59-niu-keybind-battery/results/B44.json) | missing bindings file | 0/128/1 | 0/128/1 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B45](c59-niu-keybind-battery/results/B45.json) | multi-key override on vi motion map | 38/110/0 | 38/110/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B46](c59-niu-keybind-battery/results/B46.json) | function replaces macro | 0/165/0 | 0/165/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B47](c59-niu-keybind-battery/results/B47.json) | macro in Meta map | 9/110/0 | 9/110/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B48](c59-niu-keybind-battery/results/B48.json) | read -e with a here-string | 7/0/0 | 7/0/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B49](c59-niu-keybind-battery/results/B49.json) | isolate keyseq-timeout readback | 23/110/0 | 23/110/0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |

### Default Emacs editing

| Case | Probe | niu | GNU | Verdict | Reference |
|---|---|---|---|---|---|
| [E01](c59-niu-keybind-battery/results/E01.json) | C-b insert before last | `<kilin>` | `<kilin>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E02](c59-niu-keybind-battery/results/E02.json) | C-f restore cursor | `<abXc>` | `<abXc>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E03](c59-niu-keybind-battery/results/E03.json) | C-a insert command prefix | `<ash>` | `<ash>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E04](c59-niu-keybind-battery/results/E04.json) | C-e return to tail | `<bays>` | `<bays>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E05](c59-niu-keybind-battery/results/E05.json) | C-d delete under cursor | `<iri>` | `<iri>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E06](c59-niu-keybind-battery/results/E06.json) | DEL erase previous | `<a>` | `<a>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E07](c59-niu-keybind-battery/results/E07.json) | C-h erase previous | `<a>` | `<a>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E08](c59-niu-keybind-battery/results/E08.json) | C-k kill suffix | `<hedg>` | `<hedg>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E09](c59-niu-keybind-battery/results/E09.json) | C-u kill prefix | `<d>` | `<d>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E10](c59-niu-keybind-battery/results/E10.json) | C-w remove whitespace-delimited word | `<on blue-dry>` | `<on dry>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E11](c59-niu-keybind-battery/results/E11.json) | C-y restore word | `<hot-wax>` | `<hot-wax>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E12](c59-niu-keybind-battery/results/E12.json) | C-t swap at end | `<do>` | `<do>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E13](c59-niu-keybind-battery/results/E13.json) | C-t swap in middle | `<acbd>` | `<acbd>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E14](c59-niu-keybind-battery/results/E14.json) | C-_ undo erase | `<abc>` | `<abc>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E15](c59-niu-keybind-battery/results/E15.json) | C-x C-u undo transpose | `<dog>` | `<dog>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E16](c59-niu-keybind-battery/results/E16.json) | M-b move back over word | `<sun Xray>` | `<sun Xray>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E17](c59-niu-keybind-battery/results/E17.json) | M-f advance a word | `<sunX ray>` | `<sunX ray>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E18](c59-niu-keybind-battery/results/E18.json) | M-d kill word forward | `<sun>` | `<sun>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E19](c59-niu-keybind-battery/results/E19.json) | M-DEL kill word backward | `<blue-sky>` | `<blue-sky>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E20](c59-niu-keybind-battery/results/E20.json) | M-u uppercase word | `<SKY>` | `<SKY>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E21](c59-niu-keybind-battery/results/E21.json) | M-l lowercase word | `<red>` | `<red>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E22](c59-niu-keybind-battery/results/E22.json) | M-c capitalize word | `<Tree>` | `<Tree>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E23](c59-niu-keybind-battery/results/E23.json) | M-t transpose words | `<foam sea>` | `<foam sea>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E24](c59-niu-keybind-battery/results/E24.json) | M-3 repeat insertion | `<zzz>` | `<zzz>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E25](c59-niu-keybind-battery/results/E25.json) | numeric backward char | `<aTbcd>` | `<aTbcd>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E26](c59-niu-keybind-battery/results/E26.json) | M-backslash delete spaces | `<ab>` | `<ab>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E27](c59-niu-keybind-battery/results/E27.json) | kill and yank before tail | `<seXed>` | `<seXed>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E28](c59-niu-keybind-battery/results/E28.json) | C-l redraw with point preserved | `<widne>` | `<widne>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E29](c59-niu-keybind-battery/results/E29.json) | quoted Tab | `<ab>` | `<a b>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E30](c59-niu-keybind-battery/results/E30.json) | CSI left and right | `<aib>` | `<aib>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E31](c59-niu-keybind-battery/results/E31.json) | CSI delete | `<ab>` | `<ab>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E32](c59-niu-keybind-battery/results/E32.json) | CSI Home | `<oak>` | `<oak>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E33](c59-niu-keybind-battery/results/E33.json) | CSI End | `<elms>` | `<elms>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E34](c59-niu-keybind-battery/results/E34.json) | C-x C-x exchange with mark | `<abcZxy>` | `<abcZxy>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E35](c59-niu-keybind-battery/results/E35.json) | C-y then M-y rotate kills | `<red>` | `<red>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |

### Vi insertion, commands and mode changes

| Case | Probe | niu | GNU | Verdict | Reference |
|---|---|---|---|---|---|
| [V01](c59-niu-keybind-battery/results/V01.json) | Escape then x | `<bol>` | `<bol>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V02](c59-niu-keybind-battery/results/V02.json) | h then i | `<boZlt>` | `<boZlt>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V03](c59-niu-keybind-battery/results/V03.json) | append at end | `<ash!>` | `<ash!>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V04](c59-niu-keybind-battery/results/V04.json) | 0 then w into insert | `<Zblue>` | `<Zblue>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V05](c59-niu-keybind-battery/results/V05.json) | b then insert | `<red Zsun>` | `<red Zsun>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V06](c59-niu-keybind-battery/results/V06.json) | delete to end | `<w>` | `<w>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V07](c59-niu-keybind-battery/results/V07.json) | replace character | `<reX>` | `<reX>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V08](c59-niu-keybind-battery/results/V08.json) | substitute | `<mOt>` | `<mOt>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V09](c59-niu-keybind-battery/results/V09.json) | toggle case | `<inK>` | `<inK>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V10](c59-niu-keybind-battery/results/V10.json) | delete and undo | `<ice>` | `<ice>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V11](c59-niu-keybind-battery/results/V11.json) | change from word start | `<red NEW>` | `<red NEW>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V12](c59-niu-keybind-battery/results/V12.json) | counted deletion | `<was>` | `<was>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V13](c59-niu-keybind-battery/results/V13.json) | delete whole line and re-enter insert | `<new>` | `<new>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V14](c59-niu-keybind-battery/results/V14.json) | paste deleted character | `<oka>` | `<oka>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V15](c59-niu-keybind-battery/results/V15.json) | find backward then append | `<rXadio>` | `<rXadio>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V16](c59-niu-keybind-battery/results/V16.json) | insert at start | `<owl>` | `<owl>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V17](c59-niu-keybind-battery/results/V17.json) | move to end then append | `<tallZ>` | `<tallZ>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V18](c59-niu-keybind-battery/results/V18.json) | replace mode | `<loxa>` | `<loxa>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V19](c59-niu-keybind-battery/results/V19.json) | typed vi switch | `<gat>` | `<gat>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V20](c59-niu-keybind-battery/results/V20.json) | vi to Emacs at next prompt | `<opeXn>` | `<opeXn>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V21](c59-niu-keybind-battery/results/V21.json) | vi to Emacs then vi again | `<iri>` | `<iri>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V22](c59-niu-keybind-battery/results/V22.json) | select vi with bind variable | `<padx>` | `<pa>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V23](c59-niu-keybind-battery/results/V23.json) | insert state resets between lines | `<home>` | `<home>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V24](c59-niu-keybind-battery/results/V24.json) | vi by inputrc | `<fiel>` | `<fiel>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V25](c59-niu-keybind-battery/results/V25.json) | read back bind-selected editing mode then edit | `set editing-mode vi` → `<lampx>` | `set editing-mode vi` → `<lam>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |

### History and search

| Case | Probe | niu | GNU | Verdict | Reference |
|---|---|---|---|---|---|
| [H01](c59-niu-keybind-battery/results/H01.json) | previous history at tail | `<red pea2X>` | `<red pea2X>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H02](c59-niu-keybind-battery/results/H02.json) | next after two previous | `<sky>` | `<sky>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H03](c59-niu-keybind-battery/results/H03.json) | up/down recover draft | `<now>` | `<now>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H04](c59-niu-keybind-battery/results/H04.json) | oldest via M-less | `<pea1>` | `<pea1>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H05](c59-niu-keybind-battery/results/H05.json) | end via M-greater | `<now>` | `<now>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H06](c59-niu-keybind-battery/results/H06.json) | C-r substring then accept | `<red pea2>` + CR | `<red pea2>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H07](c59-niu-keybind-battery/results/H07.json) | C-r repeat same query | `<pea1>` + CR | `<pea1>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H08](c59-niu-keybind-battery/results/H08.json) | C-g abort incremental search | `<pea1>` + CR | `<draft>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H09](c59-niu-keybind-battery/results/H09.json) | C-e leave search and append | `<pea1X>` | `<pea1X>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H10](c59-niu-keybind-battery/results/H10.json) | prefix search skips infix | `<pea1>` | `<pea1>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H11](c59-niu-keybind-battery/results/H11.json) | forward prefix after two hits | `<pea2>` | `<pea2>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H12](c59-niu-keybind-battery/results/H12.json) | substring binding | `<red pea2>` | `<red pea2>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H13](c59-niu-keybind-battery/results/H13.json) | unmatched history prefix | `<z>` | `<z>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H14](c59-niu-keybind-battery/results/H14.json) | default PageUp prefix | `<p>` | `<pea1>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H15](c59-niu-keybind-battery/results/H15.json) | vi k previous | `<sky>` | `<sky>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H16](c59-niu-keybind-battery/results/H16.json) | vi j after kk | `<sky>` | `<sky>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H17](c59-niu-keybind-battery/results/H17.json) | vi slash search | `<pea1>` | `<pea1>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H18](c59-niu-keybind-battery/results/H18.json) | last argument with M-dot | `<pea2>` | `<pea2>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H19](c59-niu-keybind-battery/results/H19.json) | M-p non-incremental search | `<pea1>` | `<pea1>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H20](c59-niu-keybind-battery/results/H20.json) | rebound reverse search | `<pea1>` + CR | `<pea1>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H21](c59-niu-keybind-battery/results/H21.json) | vi slash and query in one write | ∅ | `<pea1>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H22](c59-niu-keybind-battery/results/H22.json) | rebound forward search after repeat | `<red pea2Z>` | `<pea1Z>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H23](c59-niu-keybind-battery/results/H23.json) | substring forward after backward | `<red pea2>` | `<red pea2>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H24](c59-niu-keybind-battery/results/H24.json) | explicit PageUp prefix | `<pea1>` | `<pea1>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |

### Recording and replay

| Case | Probe | niu | GNU | Verdict | Reference |
|---|---|---|---|---|---|
| [M01](c59-niu-keybind-battery/results/M01.json) | record and call | `<aba>` | `<aba>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [M02](c59-niu-keybind-battery/results/M02.json) | two calls | `<kkk>` | `<kkk>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [M03](c59-niu-keybind-battery/results/M03.json) | play on next line | `<vX>` | `<vX>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [M04](c59-niu-keybind-battery/results/M04.json) | record movement and insert | `<aZZb>` | `<aZZb>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [M05](c59-niu-keybind-battery/results/M05.json) | record transpose | `<bza>` | `<bza>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [M06](c59-niu-keybind-battery/results/M06.json) | record backward delete | `<a>` | `<a>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [M07](c59-niu-keybind-battery/results/M07.json) | replace last recording | `<rss>` | `<rss>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [M08](c59-niu-keybind-battery/results/M08.json) | numeric call count | `<dddd>` | `<dddd>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [M09](c59-niu-keybind-battery/results/M09.json) | call before recording | `<emptyX>` | `<emptyX>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [M10](c59-niu-keybind-battery/results/M10.json) | rebind call-last-kbd-macro | `<AA>` | `<AA>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [M11](c59-niu-keybind-battery/results/M11.json) | record macro expansion | `<foxfox>` | `<foxfoxfox>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [M12](c59-niu-keybind-battery/results/M12.json) | custom recorder endpoints | `<GG>` | `<GG>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [M13](c59-niu-keybind-battery/results/M13.json) | record two separate inserts | `<abab>` | `<abab>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |

### Prefix selection and timeout

| Case | Probe | niu | GNU | Verdict | Reference |
|---|---|---|---|---|---|
| [P01](c59-niu-keybind-battery/results/P01.json) | j or jk, timeout 250 ms, gap 30 ms | `<L>` · 31.7 ms | `<L>` · 31.7 ms | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P02](c59-niu-keybind-battery/results/P02.json) | j or jk, timeout 250 ms, gap 600 ms | `<Sk>` · 602.5 ms | `<Sk>` · 600.6 ms | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P03](c59-niu-keybind-battery/results/P03.json) | j or jk, timeout 100 ms, gap 300 ms | `<Sk>` · 300.4 ms | `<Sk>` · 300.3 ms | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P04](c59-niu-keybind-battery/results/P04.json) | j or jk, timeout 900 ms, gap 300 ms | `<L>` · 300.6 ms | `<L>` · 300.6 ms | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P05](c59-niu-keybind-battery/results/P05.json) | j or jk, timeout 0 ms, gap 700 ms | `<L>` · 701.2 ms | `<L>` · 702.4 ms | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P06](c59-niu-keybind-battery/results/P06.json) | prefix and suffix in one write | `<L>` · one write | `<L>` · one write | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P07](c59-niu-keybind-battery/results/P07.json) | fallback on wrong suffix | `<St>` · 30.2 ms | `<St>` · 30.2 ms | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P08](c59-niu-keybind-battery/results/P08.json) | long then short assignment | `<L>` · 40.3 ms | `<L>` · 54.4 ms | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P09](c59-niu-keybind-battery/results/P09.json) | C-x only as prefix beyond timeout | `<>` · 601.0 ms | `<G>` · 639.4 ms | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P10](c59-niu-keybind-battery/results/P10.json) | three-byte binding in chunks | `<Ll>` · 40.2, 44.5 ms | `<T>` · 40.2, 40.2 ms | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P11](c59-niu-keybind-battery/results/P11.json) | vi fast Escape-b | `<Xred>` · 40.5 ms | `<Xred>` · 40.7 ms | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P12](c59-niu-keybind-battery/results/P12.json) | vi slow Escape-b | `<Xred>` · 751.3 ms | `<Xred>` · 750.6 ms | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P13](c59-niu-keybind-battery/results/P13.json) | vi short timeout before b | `<Xred>` · 280.4 ms | `<Xred>` · 280.4 ms | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P14](c59-niu-keybind-battery/results/P14.json) | vi long timeout before b | `<Xred>` · 281.7 ms | `<Xred>` · 281.1 ms | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P15](c59-niu-keybind-battery/results/P15.json) | Emacs delayed Meta prefix | `<redbX>` · 702.2 ms | `<Xred>` · 701.3 ms | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P16](c59-niu-keybind-battery/results/P16.json) | inputrc sets ambiguous timeout | `<Sk>` · 401.5 ms | `<Sk>` · 405.0 ms | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P17](c59-niu-keybind-battery/results/P17.json) | C-x chord within timeout | `<G>` · 30.2 ms | `<G>` · 30.2 ms | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P18](c59-niu-keybind-battery/results/P18.json) | Emacs fast Meta prefix | `<Xred>` · 30.2 ms | `<Xred>` · 30.3 ms | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P19](c59-niu-keybind-battery/results/P19.json) | three-byte binding alone | `<T>` · 70.3, 70.4 ms | `<T>` · 70.8, 70.3 ms | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P20](c59-niu-keybind-battery/results/P20.json) | three-byte binding one write with shorter alternatives | `<Ll>` · one write | `<T>` · one write | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P21](c59-niu-keybind-battery/results/P21.json) | C-x chord past default timeout | `<>` · 704.5 ms | `<G>` · 702.4 ms | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |

### Bindings, widgets and inputrc

| Case | Probe | niu | GNU | Verdict | Reference |
|---|---|---|---|---|---|
| [R01](c59-niu-keybind-battery/results/R01.json) | literal macro in rc | `<xred>` | `<xred>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R02](c59-niu-keybind-battery/results/R02.json) | function in rc | `<axb>` | `<axb>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R03](c59-niu-keybind-battery/results/R03.json) | function bound at prompt | `<aXb>` | `<aXb>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R04](c59-niu-keybind-battery/results/R04.json) | macro replaces function live | `<red>` | `<red>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R05](c59-niu-keybind-battery/results/R05.json) | function replaces macro live | `<aXb>` | `<aXb>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R06](c59-niu-keybind-battery/results/R06.json) | remove macro live | `<rs>` | `<rs>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R07](c59-niu-keybind-battery/results/R07.json) | remove default C-b | `<aXb>` | `<abX>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R08](c59-niu-keybind-battery/results/R08.json) | unbind backward-char | `<aXb>` | `<abX>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R09](c59-niu-keybind-battery/results/R09.json) | redefine C-b as forward-char | `<abX>` | `<abX>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R10](c59-niu-keybind-battery/results/R10.json) | macro with embedded motion | `<aZb>` | `<aZb>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R11](c59-niu-keybind-battery/results/R11.json) | macro invoking another macro | `<red>` | `<red>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R12](c59-niu-keybind-battery/results/R12.json) | bind -x replaces entire buffer | `<new>` | `<new>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R13](c59-niu-keybind-battery/results/R13.json) | bind -x moves point | `<Xab>` | `<Xab>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R14](c59-niu-keybind-battery/results/R14.json) | bind -x reads current point | `<3>` | `<3>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R15](c59-niu-keybind-battery/results/R15.json) | bind -x on C-x chord | `<xY>` | `<xY>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R16](c59-niu-keybind-battery/results/R16.json) | vi insert-specific macro | `<xV>` | `<xV>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R17](c59-niu-keybind-battery/results/R17.json) | vi command-specific function | `<x>` | `<x>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R18](c59-niu-keybind-battery/results/R18.json) | Emacs-specific macro in vi | `<x>` | `<x\x07>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R19](c59-niu-keybind-battery/results/R19.json) | read macro from INPUTRC | `<R>` | `<R>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R20](c59-niu-keybind-battery/results/R20.json) | reload file with bind -f | `<xXy>` | `<xXy>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R21](c59-niu-keybind-battery/results/R21.json) | conditional Bash inputrc | `<B>` | `<A>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R22](c59-niu-keybind-battery/results/R22.json) | rebind DEL to backward-char | `<oaZk>` | `<oaZ>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R23](c59-niu-keybind-battery/results/R23.json) | query after live removal, then try key | `backward-char can be invoked via "\eOD", "\e[D".` → `<Xa>` | `backward-char can be invoked via "\eOD", "\e[D".` → `<aX>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R24](c59-niu-keybind-battery/results/R24.json) | display shell widget before use | `"\C-g" "READLINE_LINE+=X"` → `<aX>` | `"\C-g": "READLINE_LINE+=X"` → `<aX>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R25](c59-niu-keybind-battery/results/R25.json) | rebind DEL with hex notation | `<oaZk>` | `<oaZ>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |

### Interactive read -e

| Case | Probe | niu | GNU | Verdict | Reference |
|---|---|---|---|---|---|
| [I01](c59-niu-keybind-battery/results/I01.json) | read -e move inside initial text | `<aZb>` | `<aZb>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [I02](c59-niu-keybind-battery/results/I02.json) | read -e transpose | `<ba>` | `<ba>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [I03](c59-niu-keybind-battery/results/I03.json) | read -e kill and yank | `<hot-word>` | `<hot-word>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [I04](c59-niu-keybind-battery/results/I04.json) | read -e Meta-b before word | `<Zabc>` | `<Zabc>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [I05](c59-niu-keybind-battery/results/I05.json) | read -e delete forward | `<a>` | `<a>` | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [I06](c59-niu-keybind-battery/results/I06.json) | read -e macro on C-g | `<x>` | `<xred>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [I07](c59-niu-keybind-battery/results/I07.json) | read -e rebound backward-char | `<abZ>` | `<aZb>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [I08](c59-niu-keybind-battery/results/I08.json) | read -e vi escape and delete | `<abc>` | `<ab>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |

## Reduced reproductions

Each ID here opens a separate paired rerun. The listed stimulus keeps the shared fixture. Setup appears first, separated by a middle dot. Each quoted Python byte string in the key sequence is a separate write, with a 70 ms pause unless overridden. ↵ separates turns. Each turn ends in an implicit CR. A quoted `'\r'` is an additional key inside a turn. For dumps the table isolates one differing entry. The JSON includes the entire output and the reason for the reduction.

### Witnesses

| Case | Reduced stimulus | niu | GNU | Verdict | Reference |
|---|---|---|---|---|---|
| [B01](c59-niu-keybind-battery/reduced/B01.json) | `bind -q beginning-of-line` | `beginning-of-line can be invoked via "\C-a", "\eOH", "\e[1~", "\e[H".` | `beginning-of-line can be invoked via "\C-a", "\eOH", "\e[H".` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B02](c59-niu-keybind-battery/reduced/B02.json) | `bind -q end-of-line` | `end-of-line can be invoked via "\C-e", "\eOF", "\e[4~", "\e[F".` | `end-of-line can be invoked via "\C-e", "\eOF", "\e[F".` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B05](c59-niu-keybind-battery/reduced/B05.json) | `bind -q backward-word` | `backward-word can be invoked via "\e\e[D", "\e[1;3D", "\e[1;5D", "\e[5D", "\eb".` | `backward-word can be invoked via "\e[1;3D", "\e[1;5D", "\eb".` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B10](c59-niu-keybind-battery/reduced/B10.json) | `bind -q history-search-backward` | `history-search-backward is not bound to any keys.` exit 1 | `history-search-backward can be invoked via "\e[5~".` exit 0 | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B17](c59-niu-keybind-battery/reduced/B17.json) | `bind -p` | lists bash-vi-complete | absent | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B18](c59-niu-keybind-battery/reduced/B18.json) | `bind -P` | lists bash-vi-complete | absent | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B19](c59-niu-keybind-battery/reduced/B19.json) | `bind -l` | lists bash-vi-complete | absent | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B22](c59-niu-keybind-battery/reduced/B22.json) | `bind -v` | `set convert-meta on` | `set convert-meta off` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B23](c59-niu-keybind-battery/reduced/B23.json) | `bind -V` | ``convert-meta is set to `on'`` | ``convert-meta is set to `off'`` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B25](c59-niu-keybind-battery/reduced/B25.json) | `bind -m vi-insert -q vi-movement-mode` | `vi-movement-mode can be invoked via "\e".` | `vi-movement-mode can be invoked via "\e\000".` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B28](c59-niu-keybind-battery/reduced/B28.json) | `bind -m emacs-meta -q backward-word` | `backward-word can be invoked via "\e[D", "[1;3D", "[1;5D", "[5D", "b".` | `backward-word can be invoked via "[1;3D", "[1;5D", "b".` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B35](c59-niu-keybind-battery/reduced/B35.json) | `bind -x '"g":x'; bind -X` | `"g" "x"` | `"g": "x"` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B38](c59-niu-keybind-battery/reduced/B38.json) | `set -o vi; bind -q vi-movement-mode` | `vi-movement-mode can be invoked via "\e".` warning | `vi-movement-mode can be invoked via "\e\000".` no warning | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B39](c59-niu-keybind-battery/reduced/B39.json) | `set -o emacs; bind -X` | warning | no warning | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B43](c59-niu-keybind-battery/reduced/B43.json) | `bind -v` | `set convert-meta on` | `set convert-meta off` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E10](c59-niu-keybind-battery/reduced/E10.json) | `'q -x'` `'\x17'` | `<->` | `<>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E29](c59-niu-keybind-battery/reduced/E29.json) | `'q a'` `'\x16'` `'\t'` `'b'` | `<ab>` | `<a b>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H06](c59-niu-keybind-battery/reduced/H06.json) | `'q a'` ↵ `'\x12'` `'a'` | `<a>` + CR | `<a>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H07](c59-niu-keybind-battery/reduced/H07.json) | `'q a'` ↵ `'q ab'` ↵ `'\x12'` `'a'` `'\x12'` | `<a>` + CR | `<a>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H08](c59-niu-keybind-battery/reduced/H08.json) | `'q a'` ↵ `'q b'` `'\x12'` `'a'` `'\x07'` | `<a>` + CR | `<b>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H14](c59-niu-keybind-battery/reduced/H14.json) | `'q a'` ↵ `'q'` `'\x1b[5~'` | `<>` | `<a>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H20](c59-niu-keybind-battery/reduced/H20.json) | `bind '"\C-g": reverse-search-history'` · `'q a'` ↵ `'\x07'` `'a'` | `<a>` + CR | `<a>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H21](c59-niu-keybind-battery/reduced/H21.json) | `set -o vi` · `'q a'` ↵ `'\x1b'` +800ms `'/a'` `'\r'` | ∅ | `<a>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [H22](c59-niu-keybind-battery/reduced/H22.json) | `bind '"\C-t": forward-search-history'` · `'q a'` ↵ `'q ab'` ↵ `'\x12'` `'a'` `'\x12'` `'\x14'` `'\x05'` | `<ab>` | `<a>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [I06](c59-niu-keybind-battery/reduced/I06.json) | `bind '"\C-g": "x"'` · `read -e -p 'I9> ' v; q "$v"` · `'\x07'` | `<>` | `<x>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [I07](c59-niu-keybind-battery/reduced/I07.json) | `bind '"\C-g": backward-char'` · `read -e -p 'I9> ' -i a v; q "$v"` · `'\x07'` `'Z'` | `<aZ>` | `<Za>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [I08](c59-niu-keybind-battery/reduced/I08.json) | `set -o vi` · `read -e -p 'I9> ' -i a v; q "$v"` · `'\x1b'` +800ms `'x'` | `<a>` | `<>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [M11](c59-niu-keybind-battery/reduced/M11.json) | `bind '"\C-g": "x"'` · `'q '` `'\x18('` `'\x07'` `'\x18)'` `'\x18e'` | `<xx>` | `<xxx>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P09](c59-niu-keybind-battery/reduced/P09.json) | `bind '"\C-xz": "G"'` · `'q '` `'\x18'` +600ms `'z'` | `<>` · 601.1 ms | `<G>` · 605.9 ms | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P10](c59-niu-keybind-battery/reduced/P10.json) | `bind '"jk": "L"'` · `bind '"jkl": "T"'` · `'q '` `'j'` +40ms `'k'` +40ms `'l'` | `<Ll>` · 40.2, 40.6 ms | `<T>` · 40.2, 40.5 ms | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P15](c59-niu-keybind-battery/reduced/P15.json) | `'q a'` `'\x1b'` +700ms `'b'` | `<ab>` · 700.8 ms | `<a>` · 700.8 ms | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P20](c59-niu-keybind-battery/reduced/P20.json) | `bind '"jk": "L"'` · `bind '"jkl": "T"'` · `'q '` `'jkl'` | `<Ll>` · one write | `<T>` · one write | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [P21](c59-niu-keybind-battery/reduced/P21.json) | `bind '"\C-xz": "G"'` · `'q '` `'\x18'` +700ms `'z'` | `<>` · 732.4 ms | `<G>` · 700.9 ms | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R07](c59-niu-keybind-battery/reduced/R07.json) | `"bind -r '\\C-b'"` ↵ `'q a'` `'\x02'` `'X'` | `<Xa>` | `<aX>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R08](c59-niu-keybind-battery/reduced/R08.json) | `'bind -u backward-char'` ↵ `'q a'` `'\x02'` `'X'` | `<Xa>` | `<aX>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R18](c59-niu-keybind-battery/reduced/R18.json) | `set -o vi` · `'q '` `'\x07'` | `<>` | `<\x07>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R21](c59-niu-keybind-battery/reduced/R21.json) | inputrc `$if Bash\n"\C-g": "A"\n$endif` · `'q '` `'\x07'` | `<>` | `<A>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R22](c59-niu-keybind-battery/reduced/R22.json) | `bind '"\C-?": backward-char'` · `'q a'` `'\x7f'` | `<a>` | `<>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R23](c59-niu-keybind-battery/reduced/R23.json) | `"bind -r '\\C-b'"` ↵ `'q a'` `'\x02'` `'X'` | ∅ → `<Xa>` | ∅ → `<aX>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R24](c59-niu-keybind-battery/reduced/R24.json) | `bind -x '"g":x'` · `'bind -X'` | `"g" "x"` | `"g": "x"` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [R25](c59-niu-keybind-battery/reduced/R25.json) | `bind '"\x7f": backward-char'` · `'q a'` `'\x7f'` | `<a>` | `<>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V22](c59-niu-keybind-battery/reduced/V22.json) | `"bind 'set editing-mode vi'"` ↵ `'q a'` `'\x1b'` +800ms `'x'` | `<ax>` | `<>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [V25](c59-niu-keybind-battery/reduced/V25.json) | `"bind 'set editing-mode vi'"` ↵ `'q a'` `'\x1b'` +800ms `'x'` | ∅ → `<ax>` | ∅ → `<>` | DIVERGENCE | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
