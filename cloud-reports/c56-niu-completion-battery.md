# C56 · Niubash completion differential

**127 MATCH · 73 DIVERGENCE · 200 fresh cases** on Niubash 1.5.10 for Linux. All 25 listing probes differed. In three probes, completing a value after an equals sign removed the option name from the displayed line. A second run with a longer quiet interval reproduced the entire recording byte for byte.

**Reference for every comparison below, including all tables and examples**

**UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**, `/bin/bash` with embedded GNU Readline. The running executable reported `rl_library_version=8.1` and `rl_readline_version=0x0802`. Both values are preserved because they disagree. All comparisons are specific to this build and environment.

[Case index](#case-index) · [Original evidence](c56-niu-completion-battery/runs.jsonl) · [Reduced reproducers](c56-niu-completion-battery/reproducers.md) · [Reduced evidence](c56-niu-completion-battery/minimized.jsonl) · [Run environment](c56-niu-completion-battery/environment.json)

| Probe | Surface | Cases | MATCH | DIVERGENCE | Bell alone |
|---|---|---:|---:|---:|---:|
| B · Generators and registrations | `-c` | 36 | 32 | 4 | 0 |
| T · Programmable triggers | PTY | 26 | 16 | 10 | 4 |
| L · Listing and display width | PTY | 25 | 0 | 25 | 0 |
| P · Path quoting and escaping | PTY | 37 | 33 | 4 | 0 |
| O · Options | PTY | 23 | 12 | 11 | 3 |
| C · Case settings | PTY | 24 | 9 | 15 | 2 |
| R · Pipes and redirections | PTY | 29 | 25 | 4 | 2 |
| **Total** | **36 batch, 164 PTY** | **200** | **127** | **73** | **11** |

These counts describe selected probes. Several exercise the same behavior at different widths or with different settings. A DIVERGENCE can represent an intentional UI choice, an additional feature, or a diagnostic difference. It does not establish a defect or a separate root cause.

## Findings

### Changes to the completed text

- **Option values.** In O12, `complete -W 'amber green' q` and `q --mode=am` followed by Tab displayed `q amber ` in niubash and `q --mode=amber ` in the reference. The same loss occurred with `complete -f` and a spaced filename (O15) and with a function (T24). In T24 both callbacks received `fa` as the current word and `=` as the previous word. The displayed replacement still differed. The reduced word-list example, mO12, uses `complete -W b q` and `q a=b`.
- **Option decoration.** O07 dropped the `-S =` suffix and O08 dropped the `-P --` prefix. A literal `=` supplied in the candidate itself survived, including with `nospace` (O05–O06). With no registered completion, niubash supplied `ls --version` and `printf --help` in O20–O21. The reference rang the bell and left both prefixes intact. No system completion scripts were sourced.
- **Paths.** Embedded, repeated and trailing spaces, escaped and quoted parents, apostrophes inside single quotes, and literal dollar signs inside double quotes agreed. P16 exposed the comma after an opening brace. The reduced file `a{,` produced `q a\{, ` versus `q a\{\, `. An ordinary comma matched in P23. Niubash left `:` and `=` unescaped where the reference backslashed them (P21–P22). In mP35, with only `-a` present, `q -` stayed unchanged in niubash and expanded to `q -a ` in the reference (P35, O18).
- **Case.** With just a file `Mango`, `echo ma` became `echo Mango ` in niubash by default and with explicit `completion-ignore-case off`. The reference left `ma` and emitted BEL (C01, C02, C19). Both completed with the setting on (C03, C21). The `-W Mango` tests with folding on completed only in niubash (C14, C22). With folding on, the reference alone completed `é` to `Éclair` (C10) and, with `completion-map-case on`, `ma-` to `ma_go` (C11).
- **Pipes and redirects.** Both completed after `|` and `|&`, including an unspaced pipe. In R11, `q > fa` called the registered function in both. Changing the operator to `>|` in R17 gave `q >| falcon ` and a callback hit in niubash, versus `q >| farm\ land ` and no hit in the reference. For `&>` both chose the file (R18). For `2>&1` followed by an argument and for a leading redirection, neither called the function. Only the reference rang the bell (R24–R25).

### What a single Tab showed

In L01 the registered words were `na nb nccc nd ne nf ng`. At 80 columns, pressing Tab once after `q n` displayed `| q na ` and a list below it in niubash. The reference retained `q n`, emitted `0x07` and showed no list. With two Tabs (L03), niubash moved the selection to `nb` and the reference printed the choices above a fresh prompt. The `| ` is visible menu decoration. The snapshots measure the displayed line, without assuming which text Enter would accept.

The following rows used the same candidates with `bind 'set show-all-if-ambiguous on'`. Each cell gives the visible row count and the **one-based starting cells of the candidates in the first row**. Niubash placed the list below the editing line, the reference above it. L11 also set `completion-display-width 19`.

| ID | PTY columns | Niubash | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
|---|---:|---|---|
| L04 | 18 | 2 rows · 1, 6, 13, 17 | 4 rows · 1, 7 |
| L05 | 24 | 2 rows · 1, 7, 15, 21 | 3 rows · 1, 7, 13 |
| L06 | 25 | 2 rows · 1, 8, 16, 22 | 2 rows · 1, 7, 13, 19 |
| L07 | 38 | 1 row · 1, 7, 13, 21, 26, 31, 36 | 2 rows · 1, 7, 13, 19 |
| L08 | 90 | 1 row · 1, 14, 27, 42, 55, 68, 81 | 1 row · 1, 7, 13, 19, 25, 31, 37 |
| L11 | 80 | 1 row · 1, 13, 25, 39, 50, 61, 72 | 3 rows · 1, 7, 13 |

L05 shows the spaces and row order at the 24-column boundary. Trailing padding is available in the raw PTY field.

```text
Niubash 1.5.10
na    nccc    ne    ng
nb    nd      nf

UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu)
na    nd    ng
nb    ne
nccc  nf
```

- With horizontal listing (L10), the first row was `na nccc ne ng` in niubash and `na nb nccc nd` in the reference, ignoring padding. With prefix elision (L17) niubash displayed `nimbus1` in full while the reference displayed `...1`.
- For CJK candidates at 23 columns (L14), both had two rows, with first-row starts at 1, 9, 17 and 1, 8, 15 respectively. The combining-mark set (L15) occupied two and three rows. The multibyte set (L16) occupied one and two. These observations include the layout policies of both editors and do not isolate a width-calculation bug.
- Setting `NIU_COMPLETION_STYLE=gnu` left the line unchanged with no first list under both rc `bind` and startup `INPUTRC` show-all settings (L18, L23, L25). With show-all absent, the second Tab in L19 produced the same two rows and spacing, below the prompt in niubash and above it in the reference. The first Tab differed by BEL. With only `NIU_COMPLETION_INTERACTION=insert` (L24), the marker and menu appeared without a selected word replacing `n`.

### Triggers, return codes and batch output

- The named, default (`-D`), initial-word (`-I`), empty-line (`-E`) and alias triggers all produced matching examples (T01–T02, T12–T17). T06, T07 and R07 had the same completion text but recorded `COMP_TYPE COMP_KEY` as `0 0` versus `9 9`. In T26 a second Tab cycled with one cumulative callback hit in niubash. The reference had two hits.
- Both retried after a callback installed a new spec and returned 124 (T21). After clearing the line, bare `exit` returned 124 in niubash and 0 in the reference. The return-1 probe (T25) similarly ended at 1 and 0. The completed text agreed in both tests.
- B08 left `pig` in `compgen -W 'pig pine pink' -X '&g' -- pi` output where the reference filtered it. In B22 niubash produced no output and status 1 for `compgen -G '*.dat' -- miss`, while the reference returned `bank.dat` and status 0. B34 added `+o fullquote` to the printed `compopt` options. B25 differed only in the warning's program name, `niu` versus `/bin/bash`.
- In the eleven bell-only cases the visible line and other compared fields agreed. The reference emitted one BEL and niubash emitted none. The case index identifies these as `bells` alone.

## Build and measurement

The branch was created from verified `origin/main` at `9432a81c366baecc0e9d732aca37cac77cfb7b69`. The original sibling rubash checkout was at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. An initial build identified the mismatch. All recorded comparisons use an isolated pair of local checkouts with the release pin from `scripts/release/rubash-pin.json`, rubash `ae6bab4bb7b390ee767cba1c9457f844d78c3b97`. The locked ruline revision was `ff34aee5504e490842b813bab2f2c32570d76610`. The build used `cargo build --locked --bin niu` with rustc 1.101.0 and Cargo 1.101.0. The resulting debug binary reported `Niubash 1.5.10` and `rubash git ae6bab4bb7b3`. Linux PTY results do not cover Windows ConPTY.

[runner.py](c56-niu-completion-battery/runner.py) launches a new process, HOME and working directory for each side of each case. [cases.py](c56-niu-completion-battery/cases.py) defines the fixtures and instructions. Names ending in `/` create directories. Other names create empty files. Both shells receive the same controlled environment, including `C.UTF-8`, `TERM=xterm-256color`, `PATH=/usr/bin:/bin` and `HISTFILE=/dev/null`. `INPUTRC` is `/dev/null` except where a case supplies its own file. No user rc is read. [readline-version.c](c56-niu-completion-battery/readline-version.c) runs separately as a temporary Bash loadable builtin solely to query the two version fields.

1. **Batch.** Invoke `--noprofile --norc -c` with the recorded script and standard input from `/dev/null`. Compare stdout, stderr and exit status exactly, including diagnostic prefixes and output order.
2. **Interactive.** Fork a controlling PTY with 40 rows and the case's column count. Invoke `--noprofile --rcfile … -i` with the controlled prompt `@ ` and the case's setup. Read through startup, type the exact prefix and check its display, then send each Tab separately. The driver answers cursor-position queries from the rendered screen. It waits for niubash's synchronized repaint terminator and a quiet interval, and uses the prompt and quiet interval for Bash. It clears the probed line with Ctrl-U before sending `exit` and Enter. The probed line is never executed. Status is the process result after bare `exit`.
3. **Capture.** The PTY master supplies the exact combined stream from launch to EOF. `strace 6.13` follows writes and vectored writes, decoding descriptor targets. The harness partitions terminal-bound writes to fd 1 and fd 2 before terminal processing and checks the ordered bytes against the master, permitting the tty's LF to CRLF conversion. Callback file writes are separate. No color or control bytes are removed from raw evidence.
4. **PTY verdict.** Compare exit status and each Tab's visible line, cursor column, menu rows with signed position relative to the active prompt, BEL count and cumulative callback log. The small VT interpreter handles the observed escape sequences, counts combining marks as zero cells and wide/fullwidth characters as two, and excludes the banner, old prompt, colors, cursor-control traffic and trailing blank cells beyond the cursor. It retains typed trailing spaces through the cursor, visible menu markers, internal padding, order and placement. Raw redraw differences alone do not change a verdict. A MATCH applies only to these measurements.
5. **Validation.** The primary run used a 0.12-second quiet interval. A full rerun at 0.24 seconds produced identical JSONL bytes, including 96,132 niubash and 9,643 reference PTY bytes across the original cases. [repeat.json](c56-niu-completion-battery/repeat.json) records the checked SHA-256. Each evidence line contains the inputs, observations, differing fields, verdict and complete UNCALIBRATED reference. The `pty`, `stdout` and `stderr` values are lossless JSON strings. Decode JSON first, then use `.encode("utf-8", "surrogateescape")`. Event offsets are half-open byte ranges. Replies record the offset after the query and the actual response.

### Reductions and replay

All 73 divergences map to [54 rerun witnesses](c56-niu-completion-battery/reproducers.md). [minimize.py](c56-niu-completion-battery/minimize.py) shortens literals, drops setup and unrelated arguments, reduces candidate sets and retains relevant settings, widths, glyphs or repeated Tabs. A witness may be shared when the extra context is unnecessary, for example ten bell-only argument cases reduce to `q ` in an empty directory. For each original and its witness, the checker requires the same differing fields and verifies each side’s status, Tab count, bells and list presence. The examples are hand-minimized for the observed behavior, with no claim of global character minimality. Witnesses are excluded from the 200-case total.

From the niubash checkout, inspect either a case or its reduction without rebuilding.

```sh
d=cloud-reports/c56-niu-completion-battery
python3 "$d/verify.py"
python3 "$d/verify.py" R17
python3 "$d/verify.py" mR17
```

For a new run on Linux, use a sibling rubash clone containing the recorded pin, the Rust toolchain, Python 3.12, `cc`, `strace` and the system `/bin/bash`. The commands below keep the product sources and recorded files intact. A new build can have a different binary hash.

```sh
d=cloud-reports/c56-niu-completion-battery
work=$(mktemp -d)
git clone --quiet --local --no-checkout . "$work/niubash"
git clone --quiet --local --no-checkout ../rubash "$work/rubash"
git -C "$work/niubash" switch --detach 9432a81c366baecc0e9d732aca37cac77cfb7b69
git -C "$work/rubash" switch --detach ae6bab4bb7b390ee767cba1c9457f844d78c3b97
(cd "$work/niubash" && cargo build --locked --bin niu)
export NIU="$work/niubash/target/debug/niu"
python3 "$d/runner.py" "$work/full" --jobs 6
python3 "$d/minimize.py" "$work/reduced" --full "$work/full/runs.jsonl"
QUIET=.24 python3 "$d/runner.py" "$work/repeat" --jobs 7
cmp "$work/full/runs.jsonl" "$work/repeat/runs.jsonl"
```

## Case index

Expand a group to see the verdict for every case. The witness column links each divergence to a reduced input and both results. `line` means the displayed text after the prompt, `cursor` is measured in cells, and `rows` includes list placement. For two Tabs the differing fields retain the Tab number. The complete reference, including the embedded editor fields, is also stored on every evidence record.

<details>
<summary>B · Generators and registrations (36)</summary>

| Case | Probe | Verdict | Differing fields | Witness | Reference |
|---|---|---|---|---|---|
| B01 | Word list, prefix and order | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B02 | Word list with no match | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B03 | Repeat a candidate | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B04 | Expand a variable in the list | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B05 | Preserve quoted space | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B06 | Negative filter | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B07 | Inverted filter | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B08 | Substitute current word in filter | DIVERGENCE | stdout | [mB08](c56-niu-completion-battery/reproducers.md#mb08) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B09 | Decorate matches | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B10 | Terminator before a long option | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B11 | Shell options | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B12 | Shopt names | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B13 | Enabled builtin names | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B14 | Reserved word | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B15 | Function name action | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B16 | Completion alias action | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B17 | Variable including unexported | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B18 | Exported only | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B19 | File name includes spaces | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B20 | Directory only with metacharacter | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B21 | Explicit dot | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B22 | Glob action and disjoint word | DIVERGENCE | status, stdout | [mB22](c56-niu-completion-battery/reproducers.md#mb22) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B23 | Fallback file generator | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B24 | Additional directories | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B25 | Noninteractive function generator | DIVERGENCE | stderr | [mB25](c56-niu-completion-battery/reproducers.md#mb25) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B26 | Inspect command registration | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B27 | Replace a registration | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B28 | Remove one, retain another | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B29 | Inspect empty-line specification | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B30 | Inspect default specification | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B31 | Inspect initial-word specification | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B32 | Mutate completion flags | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B33 | Cancel nospace | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B34 | Query complete options | DIVERGENCE | stdout | [mB34](c56-niu-completion-battery/reproducers.md#mb34) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B35 | No registration left | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| B36 | Disabled progcomp still allows generation | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |

</details>

<details>
<summary>T · Programmable triggers (26)</summary>

| Case | Probe | Verdict | Differing fields | Witness | Reference |
|---|---|---|---|---|---|
| T01 | Named function on partial word | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T02 | Named function on fresh argument | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T03 | Different command, no call | DIVERGENCE | bells | [mT03](c56-niu-completion-battery/reproducers.md#mt03) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T04 | No trigger inside initial command | DIVERGENCE | bells | [mT04](c56-niu-completion-battery/reproducers.md#mt04) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T05 | Dispatch via basename | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T06 | Callback arguments and editor variables | DIVERGENCE | callback | [mT06](c56-niu-completion-battery/reproducers.md#mt06) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T07 | Previous word after quoted whitespace | DIVERGENCE | callback | [mT06](c56-niu-completion-battery/reproducers.md#mt06) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T08 | Callback may replace unrelated prefix | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T09 | Callback calls compopt -o nospace | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T10 | Function disabled with progcomp | DIVERGENCE | bells | [mT03](c56-niu-completion-battery/reproducers.md#mt03) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T11 | Remove named spec | DIVERGENCE | bells | [mT03](c56-niu-completion-battery/reproducers.md#mt03) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T12 | Default fallback | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T13 | Named spec outranks default | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T14 | Initial word handler | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T15 | Empty line handler | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T16 | Assignment before command | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T17 | Alias expansion enabled for completion | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T18 | Completion command | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T19 | Dynamic word list | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T20 | Filter candidates before insertion | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T21 | Retry after replacing the spec | DIVERGENCE | status | [mT21](c56-niu-completion-battery/reproducers.md#mt21) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T22 | Empty reply with file fallback | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T23 | Directory fallback | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T24 | Previous word at equals sign | DIVERGENCE | line, cursor, callback | [mT24](c56-niu-completion-battery/reproducers.md#mt24) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T25 | Callback supplies a result and returns 1 | DIVERGENCE | status | [mT25](c56-niu-completion-battery/reproducers.md#mt25) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| T26 | Trigger on second Tab | DIVERGENCE | tab1.line, tab1.cursor, tab1.rows, tab1.bells, tab2.line, tab2.cursor, tab2.rows, tab2.callback | [mT26](c56-niu-completion-battery/reproducers.md#mt26) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |

</details>

<details>
<summary>L · Listing and display width (25)</summary>

| Case | Probe | Verdict | Differing fields | Witness | Reference |
|---|---|---|---|---|---|
| L01 | Defaults, no further common prefix (80 cols) | DIVERGENCE | line, cursor, rows, bells | [mL01](c56-niu-completion-battery/reproducers.md#ml01) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L02 | Defaults, longer shared prefix (80 cols) | DIVERGENCE | line, cursor, rows, bells | [mL02](c56-niu-completion-battery/reproducers.md#ml02) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L03 | Two Tabs, defaults (80 cols) | DIVERGENCE | tab1.line, tab1.cursor, tab1.rows, tab1.bells, tab2.line, tab2.cursor, tab2.rows | [mL03](c56-niu-completion-battery/reproducers.md#ml03) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L04 | Show-all, narrow (18 cols) | DIVERGENCE | line, cursor, rows | [mL04](c56-niu-completion-battery/reproducers.md#ml04) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L05 | Show-all, exact multiple (24 cols) | DIVERGENCE | line, cursor, rows | [mL05](c56-niu-completion-battery/reproducers.md#ml05) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L06 | One cell past the width boundary (25 cols) | DIVERGENCE | line, cursor, rows | [mL06](c56-niu-completion-battery/reproducers.md#ml06) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L07 | Show-all, medium (38 cols) | DIVERGENCE | line, cursor, rows | [mL07](c56-niu-completion-battery/reproducers.md#ml07) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L08 | Show-all, wide (90 cols) | DIVERGENCE | line, cursor, rows | [mL08](c56-niu-completion-battery/reproducers.md#ml08) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L09 | Show-all while extending common prefix (48 cols) | DIVERGENCE | line, cursor, rows | [mL09](c56-niu-completion-battery/reproducers.md#ml09) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L10 | Horizontal listing (25 cols) | DIVERGENCE | line, cursor, rows | [mL10](c56-niu-completion-battery/reproducers.md#ml10) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L11 | Display width lower than PTY (80 cols) | DIVERGENCE | line, cursor, rows | [mL11](c56-niu-completion-battery/reproducers.md#ml11) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L12 | List only if no extension (44 cols) | DIVERGENCE | line, cursor, rows | [mL12](c56-niu-completion-battery/reproducers.md#ml12) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L13 | Disable sorting (60 cols) | DIVERGENCE | line, cursor, rows | [mL13](c56-niu-completion-battery/reproducers.md#ml13) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L14 | Wide CJK cells (23 cols) | DIVERGENCE | line, cursor, rows | [mL14](c56-niu-completion-battery/reproducers.md#ml14) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L15 | Combining acute accent (21 cols) | DIVERGENCE | line, cursor, rows | [mL15](c56-niu-completion-battery/reproducers.md#ml15) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L16 | Distinct byte and cell counts (24 cols) | DIVERGENCE | line, cursor, rows | [mL16](c56-niu-completion-battery/reproducers.md#ml16) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L17 | Elide a long prefix (38 cols) | DIVERGENCE | line, cursor, rows | [mL17](c56-niu-completion-battery/reproducers.md#ml17) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L18 | GNU style and insert interaction (38 cols) | DIVERGENCE | rows | [mL18](c56-niu-completion-battery/reproducers.md#ml18) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L19 | GNU style and insert, two Tabs (38 cols) | DIVERGENCE | tab1.bells, tab2.rows | [mL19](c56-niu-completion-battery/reproducers.md#ml19) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L20 | No extension with cycle interaction (46 cols) | DIVERGENCE | line, cursor, rows | [mL20](c56-niu-completion-battery/reproducers.md#ml20) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L21 | Mixed directory and file suffixes (36 cols) | DIVERGENCE | line, cursor, rows | [mL21](c56-niu-completion-battery/reproducers.md#ml21) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L22 | Basenames under directory (40 cols) | DIVERGENCE | line, cursor, rows | [mL22](c56-niu-completion-battery/reproducers.md#ml22) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L23 | GNU style with default interaction (38 cols) | DIVERGENCE | rows | [mL18](c56-niu-completion-battery/reproducers.md#ml18) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L24 | Insert with default style (38 cols) | DIVERGENCE | line, cursor, rows | [mL24](c56-niu-completion-battery/reproducers.md#ml24) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| L25 | Startup show-all in insert mode (38 cols) | DIVERGENCE | rows | [mL25](c56-niu-completion-battery/reproducers.md#ml25) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |

</details>

<details>
<summary>P · Path quoting and escaping (37)</summary>

| Case | Probe | Verdict | Differing fields | Witness | Reference |
|---|---|---|---|---|---|
| P01 | Embedded space | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P02 | Two spaces | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P03 | Trailing space | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P04 | Single quote | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P05 | Double quote | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P06 | Dollar | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P07 | Literal backslash | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P08 | Backtick | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P09 | Semicolon | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P10 | Ampersand | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P11 | Bang | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P12 | Hash inside word | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P13 | Literal glob star | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P14 | Question mark | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P15 | Character class | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P16 | Brace pair | DIVERGENCE | line, cursor | [mP16](c56-niu-completion-battery/reproducers.md#mp16) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P17 | Parentheses | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P18 | Vertical bar | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P19 | Greater than | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P20 | Less than | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P21 | Colon | DIVERGENCE | line, cursor | [mP21](c56-niu-completion-battery/reproducers.md#mp21) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P22 | Equals | DIVERGENCE | line, cursor | [mP22](c56-niu-completion-battery/reproducers.md#mp22) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P23 | Comma | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P24 | UTF-8 plus space | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P25 | Directory with space | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P26 | Finish escaped basename | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P27 | Open double quote | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P28 | Open single quote | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P29 | Dollar inside double quote | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P30 | Apostrophe inside single quote | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P31 | Space in escaped parent | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P32 | Space in quoted parent | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P33 | Explicit relative path | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P34 | Hidden file with space | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P35 | Leading dash | DIVERGENCE | line, cursor | [mP35](c56-niu-completion-battery/reproducers.md#mp35) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P36 | Leading hash after slash | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P37 | cd into directory with spaces | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |

</details>

<details>
<summary>O · Options (23)</summary>

| Case | Probe | Verdict | Differing fields | Witness | Reference |
|---|---|---|---|---|---|
| O01 | Unique long switch | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O02 | Unique short switch | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O03 | Uppercase short switch | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O04 | Ambiguous long switches | DIVERGENCE | line, cursor, rows, bells | [mO04](c56-niu-completion-battery/reproducers.md#mo04) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O05 | Complete an equals-terminated option | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O06 | Equals with nospace | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O07 | Attach a suffix | DIVERGENCE | line, cursor | [mO07](c56-niu-completion-battery/reproducers.md#mo07) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O08 | Attach a prefix | DIVERGENCE | line, cursor | [mO08](c56-niu-completion-battery/reproducers.md#mo08) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O09 | After option terminator | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O10 | Exclude long switch | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O11 | Value separated by space | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O12 | Value following equals | DIVERGENCE | line, cursor | [mO12](c56-niu-completion-battery/reproducers.md#mo12) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O13 | Full token with equals | DIVERGENCE | bells | [mT03](c56-niu-completion-battery/reproducers.md#mt03) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O14 | Function examines previous option | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O15 | Filename as option value | DIVERGENCE | line, cursor | [mO15](c56-niu-completion-battery/reproducers.md#mo15) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O16 | Native set option name | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O17 | Native shopt name | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O18 | Unregistered switch with matching file | DIVERGENCE | line, cursor | [mP35](c56-niu-completion-battery/reproducers.md#mp35) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O19 | Bare double dash, one candidate | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O20 | No spec, ls long option | DIVERGENCE | line, cursor, bells | [mO20](c56-niu-completion-battery/reproducers.md#mo20) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O21 | No spec, builtin help | DIVERGENCE | line, cursor, bells | [mO21](c56-niu-completion-battery/reproducers.md#mo21) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O22 | No spec, set option | DIVERGENCE | bells | [mT03](c56-niu-completion-battery/reproducers.md#mt03) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| O23 | No spec, shopt option | DIVERGENCE | bells | [mT03](c56-niu-completion-battery/reproducers.md#mt03) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |

</details>

<details>
<summary>C · Case settings (24)</summary>

| Case | Probe | Verdict | Differing fields | Witness | Reference |
|---|---|---|---|---|---|
| C01 | Default lower prefix | DIVERGENCE | line, cursor, bells | [mC01](c56-niu-completion-battery/reproducers.md#mc01) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C02 | Explicit off | DIVERGENCE | line, cursor, bells | [mC01](c56-niu-completion-battery/reproducers.md#mc01) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C03 | Explicit on | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C04 | Exact case when enabled | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C05 | Turn on then off | DIVERGENCE | line, cursor, bells | [mC01](c56-niu-completion-battery/reproducers.md#mc01) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C06 | Turn off then on | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C07 | Fold uppercase input | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C08 | Fold in directory | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C09 | Two differently cased matches | DIVERGENCE | line, cursor, rows | [mC09](c56-niu-completion-battery/reproducers.md#mc09) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C10 | Non-ASCII initial | DIVERGENCE | line, cursor | [mC10](c56-niu-completion-battery/reproducers.md#mc10) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C11 | Dash versus underscore | DIVERGENCE | line, cursor | [mC11](c56-niu-completion-battery/reproducers.md#mc11) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C12 | nocaseglob alone | DIVERGENCE | line, cursor, bells | [mC01](c56-niu-completion-battery/reproducers.md#mc01) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C13 | nocasematch alone | DIVERGENCE | line, cursor, bells | [mC01](c56-niu-completion-battery/reproducers.md#mc01) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C14 | Folding against word list | DIVERGENCE | line, cursor, bells | [mC14](c56-niu-completion-battery/reproducers.md#mc14) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C15 | Folding against option | DIVERGENCE | line, cursor, bells | [mC15](c56-niu-completion-battery/reproducers.md#mc15) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C16 | Folding against file action | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C17 | Folding against shell function name | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C18 | Word list with nocasematch | DIVERGENCE | bells | [mT03](c56-niu-completion-battery/reproducers.md#mt03) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C19 | Startup folding off | DIVERGENCE | line, cursor, bells | [mC01](c56-niu-completion-battery/reproducers.md#mc01) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C20 | Startup folding disabled on a word list | DIVERGENCE | bells | [mT03](c56-niu-completion-battery/reproducers.md#mt03) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C21 | Startup folding on | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C22 | Startup folding enabled on a word list | DIVERGENCE | line, cursor, bells | [mC22](c56-niu-completion-battery/reproducers.md#mc22) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C23 | Override startup on with bind off | DIVERGENCE | line, cursor, bells | [mC01](c56-niu-completion-battery/reproducers.md#mc01) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| C24 | Override startup off with bind on | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |

</details>

<details>
<summary>R · Pipes and redirections (29)</summary>

| Case | Probe | Verdict | Differing fields | Witness | Reference |
|---|---|---|---|---|---|
| R01 | Command after spaced pipe | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R02 | Command after tight pipe | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R03 | Command after stderr pipe | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R04 | Function trigger after pipe | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R05 | Function trigger after tight pipe | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R06 | Function trigger after stderr pipe | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R07 | Arguments relative to pipeline segment | DIVERGENCE | callback | [mT06](c56-niu-completion-battery/reproducers.md#mt06) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R08 | Option after pipe | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R09 | Quoted pipe remains data | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R10 | Escaped pipe remains data | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R11 | Output target with active spec | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R12 | Attached output target with active spec | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R13 | Append target with active spec | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R14 | Input target with active spec | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R15 | Attached input target with active spec | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R16 | Read-write target with active spec | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R17 | Clobber target with active spec | DIVERGENCE | line, cursor, callback | [mR17](c56-niu-completion-battery/reproducers.md#mr17) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R18 | Both streams target with active spec | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R19 | Stderr target with active spec | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R20 | Numbered append target with active spec | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R21 | Here-string target with active spec | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R22 | Argument after input file | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R23 | Argument after output file | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R24 | Argument after fd duplication | DIVERGENCE | bells | [mT03](c56-niu-completion-battery/reproducers.md#mt03) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R25 | Redirection before command | DIVERGENCE | bells | [mT03](c56-niu-completion-battery/reproducers.md#mt03) | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R26 | File completion on pipe right | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R27 | Quoted target | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R28 | Escaped target | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| R29 | Two redirects and a directory | MATCH | — | — | UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |

</details>
