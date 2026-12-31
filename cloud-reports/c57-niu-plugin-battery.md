# C57 · Niubash plugin battery

**163 fresh cases · 156 MATCH · 7 DIVERGENCE · all comparisons UNCALIBRATED**

The most consequential result was **execution at the first interactive startup after installation**. With local trees shaped like oh-my-bash, Bash-it and bash-completion, `niu plugin add` alone put the manager entry into the generated loader. Each entry ran without an explicit `enable`. An ordinary shell file with the same body stayed inactive. This contradicts the user guide's blanket activation rule and agrees with the implementation's documented treatment of declared managers.

The other differences concerned the values seen by a Tab callback, the text saved in command history, when a candidate list appeared, and the wording of a syntax error. The [case ledger](#case-ledger) links to raw evidence for every comparison. The [17 reduced runs and controls](#reduced-runs-and-controls) are separate from the 163 cases.

| Family | Cases | With PTY | MATCH | DIVERGENCE |
|---|---:|---:|---:|---:|
| [Discovery and inventory](#discovery-and-inventory) | 27 | 2 | 27 | 0 |
| [Load order and startup](#load-order-and-startup) | 15 | 12 | 15 | 0 |
| [Commands and registration](#commands-and-registration) | 23 | 0 | 23 | 0 |
| [Failure and recovery](#failure-and-recovery) | 20 | 5 | 19 | 1 |
| [Environment](#environment) | 24 | 15 | 24 | 0 |
| [Interactive completion](#interactive-completion) | 34 | 34 | 31 | 3 |
| [Restarts and activation](#restarts-and-activation) | 20 | 20 | 17 | 3 |
| **Total** | **163** | **88** | **156** | **7** |

## Divergences and reduced reproductions

### R08, R09, R10 · Manager entries run after add

**UNCALIBRATED · niubash 1.5.10 · [Plugins, lines 39–57](../docs/src/plugins.md#L39-L57)**

For each row, start with an empty home. Write `echo '@57|x'` followed by LF into the entry below. Run `niu plugin add "$PWD/p"`, then launch `niu -i` and exit at the first prompt. The test rc sets only the prompt. The reference predicts no entry output. All three reduced runs emitted `@57|x` before the prompt and exited 0.

| Case | Smallest tree used | Change that suppressed execution |
|---|---|---|
| [R08](c57-niu-plugin-battery/runs/R08.json) | [`p/oh-my-bash.sh`](c57-niu-plugin-battery/reduced/R08-entry.json) | [Rename to `p/x.sh`](c57-niu-plugin-battery/reduced/R08-wild.json) |
| [R09](c57-niu-plugin-battery/runs/R09.json) | [`p/bash_it.sh` and empty `p/lib/composure.bash`](c57-niu-plugin-battery/reduced/R09-entry.json) | [Omit the empty file](c57-niu-plugin-battery/reduced/R09-wild.json) |
| [R10](c57-niu-plugin-battery/runs/R10.json) | [`p/bash_completion`](c57-niu-plugin-battery/reduced/R10-entry.json) | [Rename to `p/x.sh`](c57-niu-plugin-battery/reduced/R10-wild.json) |

The full cases also captured `plugin list --json` and the generated loader. The inventory already reported `activated: true`. The [whole-source rule](../crates/niubash-runtime/src/plugins/assets_generation.rs#L62-L70) and [manager defaults](../crates/niubash-runtime/src/plugins/assets_generation.rs#L206-L219) explain the observation. The verdict uses the public guide. The marker establishes entry execution only. It says nothing about whether an unselected third-party asset inside a real framework would run.

### T15 · A Tab callback sees two zeroes

**UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) · embedded GNU Readline 0x0802, version string 8.1**

In [T15](c57-niu-plugin-battery/runs/T15.json) the plugin command received `k0-0` in niubash and `k9-9` in GNU Bash. Both exited 0. This difference can change the branch taken by a completer that checks how it was called.

For the reduced interactive cases, install the snippet as `p/x.sh`, enable `p/x.sh`, and start a fresh `niu -i` with `NIU_COMPLETION_STYLE=gnu`. The GNU run sources the same installed file from its own rc. In the key sequences below `␠` denotes a space.

```bash
i(){ echo "@57|$1"; }
f(){ COMPREPLY=($COMP_KEY); }
complete -F f i
```

Type `i␠`, Tab, Enter. [COMP_KEY alone](c57-niu-plugin-battery/reduced/T15-key.json) yielded `0` versus `9`. Replacing it with [COMP_TYPE alone](c57-niu-plugin-battery/reduced/T15-type.json) produced the same split. A [literal 9](c57-niu-plugin-battery/reduced/T15-literal.json) reached the command in both shells.

### T25 · Completion drops the opening quote from history

**UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) · embedded GNU Readline 0x0802, version string 8.1**

Both shells in [T25](c57-niu-plugin-battery/runs/T25.json) passed the command one argument, `lemon`. The submitted lines differed. The reduced plugin reads the history entry so this observation is independent of screen coloring.

```bash
i(){ echo "@57|$(history 1)"; }
complete -W x i
```

Type `i␠"`, Tab, Enter. [Niubash saved `i x ` and GNU Bash saved `i "x" `](c57-niu-plugin-battery/reduced/T25-quote.json), including the trailing space. [Omitting the opening quote](c57-niu-plugin-battery/reduced/T25-plain.json) made the entries equal. Both exited 0.

### T29 · A list appears one Tab earlier

**UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) · embedded GNU Readline 0x0802, version string 8.1**

[T29](c57-niu-plugin-battery/runs/T29.json) submitted `peri` in both shells. Only niubash had displayed `peridot` and `periwinkle` after two Tabs. Its [documented GNU style](../docs/src/completion.md#L96-L99) describes a second-Tab list. The comparison here is with the actual local editor.

```bash
i(){ echo "@57|$1"; }
complete -W "qx qy" i
```

Type `i␠`, press Tab the indicated number of times, then Enter. [Once](c57-niu-plugin-battery/reduced/T29-tabs1.json) gave no list in either shell. [Twice](c57-niu-plugin-battery/reduced/T29-tabs2.json) printed both words only in niubash. [Three times](c57-niu-plugin-battery/reduced/T29-tabs3.json) printed both words in both shells. Each command received `q` and exited 0.

### F06 · Extra context in the incomplete conditional diagnostic

**UNCALIBRATED · GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**

In [F06](c57-niu-plugin-battery/runs/F06.json), both shells printed `before`, returned 2 from sourcing, printed `after:2` and exited 0. Niubash identified the opening `if` and its line in stderr. A [two-byte plugin](c57-niu-plugin-battery/reduced/F06-if.json) containing just `if` retained the difference. An [empty file](c57-niu-plugin-battery/reduced/F06-empty.json) passed.

[Direct sourcing](c57-niu-plugin-battery/reduced/F06-direct.json) reproduced it without the manager or generated loader. Create `x` with `printf if > x` and run each shell with `-c '. ./x'`. Both had empty stdout and exited 2. These are the stderr lines in niubash and GNU order.

```text
./x: line 2: syntax error: unexpected end of file from `if' command on line 1
./x: line 2: syntax error: unexpected end of file
```

## Other observations

- **Discovery and order.** The menu placed missing sources before ready ones. Adding `zeta`, `beta`, `alpha` produced the startup sequence `alpha → beta → zeta`. Files selected in reverse order ran as `a.bash → m/f.sh → z.sh`. O02 uses that explicit sourcing order in UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu). Rc aliases and functions won over the plugin definitions.
- **Startup and failures.** Plain `-c` skipped the plugin and rc. `-C` exposed `jade:rc`. POSIX login emitted profile, plugin, then `ENV` markers. An explicit `return 4` in one plugin let the next file and the shell run. An `exit 31` stopped startup before the rc and first prompt.
- **Restarts.** The command in R01 appeared, disappeared and returned following the corresponding verbs. The R05 Tab probe submitted `cantaloupe → can → cantaloupe`. Turning the loader off and back on preserved its contents. Removing a legacy block restored automatic loading.

## Build and comparison method

The branch started at `origin/main` commit `9432a81c366baecc0e9d732aca37cac77cfb7b69`. I ran `cargo build --locked` and used the resulting `target/debug/niu` 1.5.10 on Debian GNU/Linux 13 x86_64. The workspace path override used the clean sibling Rubash tree at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`, which differs from the [release pin](../scripts/release/rubash-pin.json). The lockfile selects Ruline `ff34aee5504e490842b813bab2f2c32570d76610`. [Build evidence](c57-niu-plugin-battery/environment.json) includes the banner, build log, tool versions, binary and lockfile hashes, and plugin help.

All comparisons are **UNCALIBRATED**. Each JSON record names the reference and its version. The findings apply to these builds and local synthetic plugin trees on Linux. The manager fixtures reproduce the required filenames and use small, observable shell bodies. No third-party framework download was involved.

- **78 GNU comparisons** used **UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)** at `/usr/bin/bash`. For PTY sessions, Bash's embedded GNU Readline reported two different version indicators in its ELF data. [The version probe](c57-niu-plugin-battery/provenance.py) read `rl_readline_version = 0x0802` and `rl_library_version = "8.1"`. Both are recorded. No separate system Readline package was assumed.
- **85 documented comparisons** used **UNCALIBRATED niubash 1.5.10 at `9432a81c`**. The ledger cites the guide, command help, or in-tree contract comments and descriptors used for each feature. The latter test consistency with the checkout and have no independent GNU equivalent. CLI cases check the indicated state and success or refusal. Raw messages and numeric exit codes remain available even when the contract only specifies success or failure.
- **Isolation.** Each primary case had a fresh working directory, home and explicit environment. Each restart launched a new process against the case's saved state. `LC_ALL=C.UTF-8`, `TERM=xterm-256color`, `INPUTRC=/dev/null` and `HISTFILE=/dev/null` were fixed. Each test created its own plugin files. The [stimuli](c57-niu-plugin-battery/cases.py) and each record include setup steps.
- **Pipes.** The GNU comparisons check exact stdout, stderr and final status. Most launch niubash with `-c` to dot the real generated loader and GNU Bash with `--noprofile --norc -c` to dot the selected installed file directly. E13 instead supplies the generated loader to both through `BASH_ENV`. Startup tests separately exercise automatic loading. A failed setup for a GNU comparison aborts the run.
- **PTYs.** The [Python driver](c57-niu-plugin-battery/pty_driver.py) creates a controlling PTY, sets a 36-row, 132-column window, waits for a prompt or menu, sends keys and drains through terminal close. It responds to cursor-position requests with a fixed row 5, column 1 and uses a 35 ms quiet interval between input chunks. Each normal PTY has one combined byte stream. A separate replay starts from the same home snapshot with stdout on another PTY and stdin and stderr on the controlling PTY. The split streams preserve the separate channels of that replay. The primary run determines persisted state. The driver checks that exit and marked records agree between captures.
- **Interactive verdicts.** The tests compare the ordered `@57|` payloads and exit status. The marker never occurs literally in the keystrokes. The command usually reports its argument count and joined arguments. T25 also captures `history 1`. T29 checks for both candidate strings on the wire. D26 and D27 check menu text with color codes removed. The ledger uses the niubash completion contract for T31–T34. Terminal redraws, greetings, bells and escape sequences are preserved in the files and do not determine semantic equality. A case is MATCH exactly when every listed check agrees.

The 88 PTY cases produced 113 primary niubash sessions with **59,844 combined bytes** plus their split replays. The corpus also contains 420 piped niubash invocations including setup, 43 piped GNU invocations and 35 primary GNU PTY sessions with split replays. Totals exclude all reduction runs.

## Reproduce and inspect

From the checkout root, with Cargo on PATH, the sibling Rubash revision above, Python 3.12, GNU readelf and the recorded system shell available, use the following commands. The runner checks the embedded editor versions before recording. Rerun output goes to a new directory. Generated paths, installation times and redraw boundaries can vary.

```bash
cargo build --locked
cd cloud-reports/c57-niu-plugin-battery
python3 -B verify.py
out=$(mktemp -d)
python3 -B run.py --out "$out/runs"
python3 -B reduce.py --out "$out/reduced"
python3 -B verify.py "$out"
python3 -B ledger.py "$out" > "$out/ledger.md"
```

For a subset, append case IDs to the [runner](c57-niu-plugin-battery/run.py), for example `python3 -B run.py --out "$out/subset" R08 F06 T15`. The [verifier](c57-niu-plugin-battery/verify.py) expects the full corpus. It checks IDs and labels, recalculates verdicts from the checks, checks terminal write offsets, re-extracts GNU comparison data, and requires a failing witness and a passing control for every divergence. [reduce.py](c57-niu-plugin-battery/reduce.py) contains the reduced fixtures.

### Reading the evidence

Each ID below opens one JSON file. `steps` contains each fixture write, environment change, invocation and recorded snapshot in order. `checks[].after` counts preceding steps including the one just observed. `reference` at the top labels all checks in that record. In an invocation, pipe `stdout`, `stderr` and `exit` are direct fields. PTY `combined.pty` is the exact master output. The replay stores `split.stdout` and `split.stderr`. Each has its own `exit` and `writes`, including terminal replies and the byte offsets preceding each write.

Byte strings use a one-to-one Latin-1 mapping inside ASCII-escaped JSON. After JSON parsing, `.encode("latin1")` recovers the original bytes, including NUL, CR, LF and ESC. Snapshot text uses UTF-8 with surrogate escapes. For example, this prints a safe representation of T15's actual terminal bytes.

```python
import json
from pathlib import Path

record = json.loads(Path("runs/T15.json").read_text())
for step in record["steps"]:
    if "combined" in step:
        print(step["argv"][0], repr(step["combined"]["pty"].encode("latin1")))
```

## Case ledger

The observation column summarizes the tested fields. Pipe entries show stdout and final status, with `+ stderr` for a nonempty diagnostic channel. PTY entries show ordered records and status, with arrows between launches. `$SRC` abbreviates the default sources directory. Ref gives the differing expectation. Matching values appear once. The JSON retains full paths, exact diagnostics, inputs, state checks and both sides of each comparison. The last table lists reductions separately.

### Discovery and inventory

| Record | Probe | Niubash observation | UNCALIBRATED reference | Verdict |
|---|---|---|---|---|
| [D01](c57-niu-plugin-battery/runs/D01.json) | Empty home has no installed sources | `inventory []` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) | MATCH |
| [D02](c57-niu-plugin-battery/runs/D02.json) | Discover advertises managers without installing | `catalog names true, home entries []` | UNCALIBRATED niubash 1.5.10 [advanced-usage.md L469-512](../docs/src/advanced-usage.md#L469-L512) | MATCH |
| [D03](c57-niu-plugin-battery/runs/D03.json) | Discover reports installed snapshot read-only | `ready source true, unchanged files true` | UNCALIBRATED niubash 1.5.10 [advanced-usage.md L469-512](../docs/src/advanced-usage.md#L469-L512) | MATCH |
| [D04](c57-niu-plugin-battery/runs/D04.json) | Nested scripts, same basename and unrelated text | `a.sh fragment, b.bash fragment, n/a.sh fragment` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) + [descriptors_enumerate.rs L48-61,89-110,161-166](../crates/niubash-runtime/src/plugins/descriptors_enumerate.rs#L48-L61) | MATCH |
| [D05](c57-niu-plugin-battery/runs/D05.json) | Shebang script versus source fragment | `lib.bash fragment, run.sh script` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) + [descriptors_enumerate.rs L48-61,89-110,161-166](../crates/niubash-runtime/src/plugins/descriptors_enumerate.rs#L48-L61) | MATCH |
| [D06](c57-niu-plugin-battery/runs/D06.json) | Installer and test files remain visible | `install.sh installer/test-like, tests/ok.sh installer/test-like` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) + [descriptors_enumerate.rs L48-61,89-110,161-166](../crates/niubash-runtime/src/plugins/descriptors_enumerate.rs#L48-L61) | MATCH |
| [D07](c57-niu-plugin-battery/runs/D07.json) | Visible extensionless shebang versus README and hidden entry | `color script, other.sh fragment` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) + [descriptors_enumerate.rs L48-61,89-110,161-166](../crates/niubash-runtime/src/plugins/descriptors_enumerate.rs#L48-L61) | MATCH |
| [D08](c57-niu-plugin-battery/runs/D08.json) | Space and Unicode in tree-relative asset names | `niña.bash fragment, kit v2/red leaf.sh fragment` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) + [descriptors_enumerate.rs L48-61,89-110,161-166](../crates/niubash-runtime/src/plugins/descriptors_enumerate.rs#L48-L61) | MATCH |
| [D09](c57-niu-plugin-battery/runs/D09.json) | Reject tree without a sourceable file | `refusal, diagnosis true, installation []` | UNCALIBRATED niubash 1.5.10 [plugins-guide.md L257-258](../docs/plugins-guide.md#L257-L258) | MATCH |
| [D10](c57-niu-plugin-battery/runs/D10.json) | Explicit id and local snapshot independent of original | `id "cobalt", installed bytes "echo old"` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) + niu plugin --help (add) | MATCH |
| [D11](c57-niu-plugin-battery/runs/D11.json) | Single local file with explicit id | `candidate names ["one.sh"]` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) + niu plugin --help (add) | MATCH |
| [D12](c57-niu-plugin-battery/runs/D12.json) | OMB entry takes precedence over loose scripts | `adapter "oh-my-bash", install id "oh-my-bash"` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) | MATCH |
| [D13](c57-niu-plugin-battery/runs/D13.json) | Complete Bash-it fingerprint | `adapter "bash-it", install id "bash-it"` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) | MATCH |
| [D14](c57-niu-plugin-battery/runs/D14.json) | Bash-it without composure falls back to file | `adapter "file", install id "p"` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) | MATCH |
| [D15](c57-niu-plugin-battery/runs/D15.json) | bash_completion without a suffix | `adapter "bash-completion", install id "bash-completion"` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) | MATCH |
| [D16](c57-niu-plugin-battery/runs/D16.json) | bpkg.json uses array-valued scripts | `adapter "bpkg", install id "p"` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) | MATCH |
| [D17](c57-niu-plugin-battery/runs/D17.json) | package.json scripts array | `adapter "bpkg", install id "p"` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) | MATCH |
| [D18](c57-niu-plugin-battery/runs/D18.json) | npm scripts object leaves wild files | `adapter "file", install id "p"` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) | MATCH |
| [D19](c57-niu-plugin-battery/runs/D19.json) | OMB distinguishes alias, completion, plugin and theme | `kinds {"cloud": "alias", "sand": "completion", "rain": "plugin", "storm": "theme"}` | UNCALIBRATED niubash 1.5.10 [descriptors.rs L134-181](../crates/niubash-runtime/src/plugins/descriptors.rs#L134-L181) + [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) | MATCH |
| [D20](c57-niu-plugin-battery/runs/D20.json) | No implicit entry when enabling an entire wild tree | `refusal, selection advice true` | UNCALIBRATED niubash 1.5.10 [plugins-guide.md L267-269](../docs/plugins-guide.md#L267-L269) | MATCH |
| [D21](c57-niu-plugin-battery/runs/D21.json) | Ambiguous unqualified script across sources | `refusal, selections [false, false]` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) | MATCH |
| [D22](c57-niu-plugin-battery/runs/D22.json) | Qualified choice resolves same-name collision | `selections {"ocean": false, "river": true}` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L15-41,67-73](../docs/plugins-quickref.md#L15-L41) | MATCH |
| [D23](c57-niu-plugin-battery/runs/D23.json) | Duplicate declaration refusal | `refusal, duplicate diagnostic true` | UNCALIBRATED niubash 1.5.10 [plugins-quickref.md L34,117-118](../docs/plugins-quickref.md#L34) | MATCH |
| [D24](c57-niu-plugin-battery/runs/D24.json) | Registered completion distinguished from other wild scripts | `kinds {"paint.sh": "completion", "tool.sh": "plugin"}` | UNCALIBRATED niubash 1.5.10 [descriptors_enumerate.rs L48-61,89-110,161-166](../crates/niubash-runtime/src/plugins/descriptors_enumerate.rs#L48-L61) | MATCH |
| [D25](c57-niu-plugin-battery/runs/D25.json) | UI refuses pipes and suggests CLI | `refusal, repair true` | UNCALIBRATED niubash 1.5.10 [plugins.md L171-178,198-200](../docs/src/plugins.md#L171-L178) | MATCH |
| [D26](c57-niu-plugin-battery/runs/D26.json) PTY | Menu shows missing sources before ready ones | `sections in order true, repair and ready counts [true, true], Esc status 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L171-178,198-200](../docs/src/plugins.md#L171-L178) | MATCH |
| [D27](c57-niu-plugin-battery/runs/D27.json) PTY | Open installed section and return with Esc | `installed row true, exit 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L171-178,198-200](../docs/src/plugins.md#L171-L178) | MATCH |

### Load order and startup

| Record | Probe | Niubash observation | UNCALIBRATED reference | Verdict |
|---|---|---|---|---|
| [O01](c57-niu-plugin-battery/runs/O01.json) PTY | Reverse add order versus source id order | `["alpha", "beta", "zeta", "live"] / 0` | UNCALIBRATED niubash 1.5.10 [assets_generation.rs L242-247](../crates/niubash-runtime/src/plugins/assets_generation.rs#L242-L247) + [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | MATCH |
| [O02](c57-niu-plugin-battery/runs/O02.json) PTY | Reverse file enable order versus explicit a, m, z sourcing | `["a.bash", "m/f.sh", "z.sh", "live"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [O03](c57-niu-plugin-battery/runs/O03.json) PTY | Lexical source order supplies a function to the next plugin | `["violet", "live"] / 0` | UNCALIBRATED niubash 1.5.10 [assets_generation.rs L242-247](../crates/niubash-runtime/src/plugins/assets_generation.rs#L242-L247) + [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | MATCH |
| [O04](c57-niu-plugin-battery/runs/O04.json) PTY | Same command in two sources, last definition wins | `["wax"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [O05](c57-niu-plugin-battery/runs/O05.json) PTY | User function overrides plugin definition | `["init", "rc"] / 0` | UNCALIBRATED niubash 1.5.10 [getting-started.md L172-197](../docs/src/getting-started.md#L172-L197) | MATCH |
| [O06](c57-niu-plugin-battery/runs/O06.json) PTY | User alias overrides plugin alias | `["init", "rc"] / 0` | UNCALIBRATED niubash 1.5.10 [getting-started.md L172-197](../docs/src/getting-started.md#L172-L197) | MATCH |
| [O07](c57-niu-plugin-battery/runs/O07.json) PTY | Rc reads plugin export then replaces it | `["jade", "blue"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | MATCH |
| [O08](c57-niu-plugin-battery/runs/O08.json) PTY | POSIX startup loads plugin before ENV and skips rc | `["env:jade", "env"] / 0` | UNCALIBRATED niubash 1.5.10 [advanced-usage.md L94-109](../docs/src/advanced-usage.md#L94-L109) | MATCH |
| [O09](c57-niu-plugin-battery/runs/O09.json) PTY | POSIX login order across profile, plugin and ENV | `["profile", "plugin:profile", "env:jade", "jade"] / 0` | UNCALIBRATED niubash 1.5.10 [advanced-usage.md L94-109](../docs/src/advanced-usage.md#L94-L109) | MATCH |
| [O10](c57-niu-plugin-battery/runs/O10.json) PTY | A legacy managed block suppresses second execution | `["body", "live"] / 0` | UNCALIBRATED niubash 1.5.10 [getting-started.md L172-197](../docs/src/getting-started.md#L172-L197) | MATCH |
| [O11](c57-niu-plugin-battery/runs/O11.json) PTY | Reconcile a changed manifest only on explicit sync | `["jade"] / 0 → ["none"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins-guide.md L140-167](../docs/plugins-guide.md#L140-L167) + [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | MATCH |
| [O12](c57-niu-plugin-battery/runs/O12.json) | Repeat sync leaves loader byte-identical | `unchanged row true, loader unchanged true` | UNCALIBRATED niubash 1.5.10 [loader.rs L10-16](../crates/niubash-runtime/src/plugins/loader.rs#L10-L16) + [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | MATCH |
| [O13](c57-niu-plugin-battery/runs/O13.json) | Simple -c skips activated plugin and rc | `"absent\n" / 0` | UNCALIBRATED niubash 1.5.10 [advanced-usage.md L49-75](../docs/src/advanced-usage.md#L49-L75) | MATCH |
| [O14](c57-niu-plugin-battery/runs/O14.json) | One-shot REPL -C runs the loader before rc | `"jade:rc\n" / 0` | UNCALIBRATED niubash 1.5.10 [getting-started.md L130-132](../docs/src/getting-started.md#L130-L132) + [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | MATCH |
| [O15](c57-niu-plugin-battery/runs/O15.json) PTY | Sourced asset with spaces in directory and basename | `["jade"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |

### Commands and registration

| Record | Probe | Niubash observation | UNCALIBRATED reference | Verdict |
|---|---|---|---|---|
| [C01](c57-niu-plugin-battery/runs/C01.json) | Argument boundaries include blank and glob | `"3\ntwo words\n\n*\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C02](c57-niu-plugin-battery/runs/C02.json) | Function name with a dash | `"ink:blue\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C03](c57-niu-plugin-battery/runs/C03.json) | Function has nonzero final status | `"dry\n" / 19` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C04](c57-niu-plugin-battery/runs/C04.json) | Function stderr independent of stdout | `"pen\n" + stderr / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C05](c57-niu-plugin-battery/runs/C05.json) | Pipeline consumes plugin output | `"COBALT\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C06](c57-niu-plugin-battery/runs/C06.json) | Nested helper and caller local | `"green\ngold\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C07](c57-niu-plugin-battery/runs/C07.json) | Command substitution isolates plugin state | `"4\n3\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C08](c57-niu-plugin-battery/runs/C08.json) | Repeated calls mutate state | `"1\n2\n3\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C09](c57-niu-plugin-battery/runs/C09.json) | Plugin export passed to child command | `"midnight blue\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C10](c57-niu-plugin-battery/runs/C10.json) | Input forwarded to function | `"<  green\\leaf  >\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C11](c57-niu-plugin-battery/runs/C11.json) | Alias installed with expand_aliases | `"dye blue\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C12](c57-niu-plugin-battery/runs/C12.json) | Type and command lookup | `"function\nink\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C13](c57-niu-plugin-battery/runs/C13.json) | Function overrides a builtin | `"ink:tag\nfunction\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C14](c57-niu-plugin-battery/runs/C14.json) | Unset exported plugin function | `"" / 1` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C15](c57-niu-plugin-battery/runs/C15.json) | Chain after command failure | `"retry:23\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C16](c57-niu-plugin-battery/runs/C16.json) | Source path at definition and call | `"$SRC/p/x.sh\|$SRC/p/x.sh\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C17](c57-niu-plugin-battery/runs/C17.json) | Array argument quoting | `"[x y]\n[*]\n[]\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C18](c57-niu-plugin-battery/runs/C18.json) | Plugin registers a word list | `"complete -W 'navy teal' ink\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C19](c57-niu-plugin-battery/runs/C19.json) | Plugin replaces a compspec | `"complete -F _ink ink\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C20](c57-niu-plugin-battery/runs/C20.json) | Removing one of two shared specs | `"complete -W 'blue' nib\n" / 1` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C21](c57-niu-plugin-battery/runs/C21.json) | Function emits NUL-delimited records | `"a\u0000b c\u0000" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C22](c57-niu-plugin-battery/runs/C22.json) | Function installed by eval | `"tool:pen\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [C23](c57-niu-plugin-battery/runs/C23.json) | Plugin loads sibling by source directory | `"nib\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |

### Failure and recovery

| Record | Probe | Niubash observation | UNCALIBRATED reference | Verdict |
|---|---|---|---|---|
| [F01](c57-niu-plugin-battery/runs/F01.json) | Bare framework dependency missing | `"" + stderr / 127` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [F02](c57-niu-plugin-battery/runs/F02.json) | Explicit load failure preserves status | `"" + stderr / 37` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [F03](c57-niu-plugin-battery/runs/F03.json) | Plugin ending with false | `"" / 1` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [F04](c57-niu-plugin-battery/runs/F04.json) | Partial definition survives return | `"status:8\npartial\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [F05](c57-niu-plugin-battery/runs/F05.json) | Plugin exit stops caller | `"stop\n" / 29` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [F06](c57-niu-plugin-battery/runs/F06.json) | Malformed conditional at EOF | `"before\nafter:2\n" + stderr (unexpected end of file from 'if' command on line 2) / 0`<br>Ref `"before\nafter:2\n" + stderr (unexpected end of file) / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | **DIVERGENCE** |
| [F07](c57-niu-plugin-battery/runs/F07.json) | Unmatched quote after export | `"2:top\n" + stderr / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [F08](c57-niu-plugin-battery/runs/F08.json) | Syntax error inside function definition | `"after:2\n" + stderr / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [F09](c57-niu-plugin-battery/runs/F09.json) | Missing sibling file | `"" + stderr / 1` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [F10](c57-niu-plugin-battery/runs/F10.json) | Subshell exits while plugin continues | `"inner:11\nouter:0\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [F11](c57-niu-plugin-battery/runs/F11.json) | Errexit during plugin load | `"" / 1` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [F12](c57-niu-plugin-battery/runs/F12.json) | Nounset load error | `"" + stderr / 127` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [F13](c57-niu-plugin-battery/runs/F13.json) | Invalid completion option | `"" + stderr / 2` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [F14](c57-niu-plugin-battery/runs/F14.json) | Missing framework helper followed by a command | `"recovered\n" + stderr / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [F15](c57-niu-plugin-battery/runs/F15.json) PTY | Failed load followed by healthy plugin at real startup | `["bad", "ok", "live"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [F16](c57-niu-plugin-battery/runs/F16.json) PTY | Exit in enabled plugin preempts first prompt and rc | `["abort"] / 31` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [F17](c57-niu-plugin-battery/runs/F17.json) PTY | Missing installed tree silently skipped at startup | `["live"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins-guide.md L264-266](../docs/plugins-guide.md#L264-L266) | MATCH |
| [F18](c57-niu-plugin-battery/runs/F18.json) | Missing tree cannot enable | `refusal, missing in listing true` | UNCALIBRATED niubash 1.5.10 [plugins.md L190-191](../docs/src/plugins.md#L190-L191) | MATCH |
| [F19](c57-niu-plugin-battery/runs/F19.json) PTY | Invalid generated header blocked before rc | `["live"] / 0` | UNCALIBRATED niubash 1.5.10 [loader.rs L37-41,341-349](../crates/niubash-runtime/src/plugins/loader.rs#L37-L41) | MATCH |
| [F20](c57-niu-plugin-battery/runs/F20.json) PTY | Non-UTF8 loader diagnosed and skipped | `["live"] / 0` | UNCALIBRATED niubash 1.5.10 [loader.rs L116-126,341-349](../crates/niubash-runtime/src/plugins/loader.rs#L116-L126) | MATCH |

### Environment

| Record | Probe | Niubash observation | UNCALIBRATED reference | Verdict |
|---|---|---|---|---|
| [E01](c57-niu-plugin-battery/runs/E01.json) PTY | Loader switch off at install and startup | `["none"] / 0` | UNCALIBRATED niubash 1.5.10 [loader.rs L158-163](../crates/niubash-runtime/src/plugins/loader.rs#L158-L163) | MATCH |
| [E02](c57-niu-plugin-battery/runs/E02.json) PTY | Loader switch mixed-case false | `["none"] / 0` | UNCALIBRATED niubash 1.5.10 [loader.rs L158-163](../crates/niubash-runtime/src/plugins/loader.rs#L158-L163) | MATCH |
| [E03](c57-niu-plugin-battery/runs/E03.json) PTY | Loader switch numeric zero | `["none"] / 0` | UNCALIBRATED niubash 1.5.10 [loader.rs L158-163](../crates/niubash-runtime/src/plugins/loader.rs#L158-L163) | MATCH |
| [E04](c57-niu-plugin-battery/runs/E04.json) PTY | Loader switch upper-case NO | `["none"] / 0` | UNCALIBRATED niubash 1.5.10 [loader.rs L158-163](../crates/niubash-runtime/src/plugins/loader.rs#L158-L163) | MATCH |
| [E05](c57-niu-plugin-battery/runs/E05.json) PTY | Loader switch empty retains loading | `["jade"] / 0` | UNCALIBRATED niubash 1.5.10 [loader.rs L158-163](../crates/niubash-runtime/src/plugins/loader.rs#L158-L163) | MATCH |
| [E06](c57-niu-plugin-battery/runs/E06.json) PTY | Loader switch unrecognized value retains loading | `["jade"] / 0` | UNCALIBRATED niubash 1.5.10 [loader.rs L158-163](../crates/niubash-runtime/src/plugins/loader.rs#L158-L163) | MATCH |
| [E07](c57-niu-plugin-battery/runs/E07.json) PTY | Alternate sources root with whitespace | `["jade"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins-guide.md L340-347](../docs/plugins-guide.md#L340-L347) | MATCH |
| [E08](c57-niu-plugin-battery/runs/E08.json) PTY | Runtime sources root resolves a different tree | `["coral"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins-guide.md L24-36,340-347](../docs/plugins-guide.md#L24-L36) | MATCH |
| [E09](c57-niu-plugin-battery/runs/E09.json) PTY | Missing overridden root does not fall through | `["none"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins-guide.md L24-36,340-347](../docs/plugins-guide.md#L24-L36) | MATCH |
| [E10](c57-niu-plugin-battery/runs/E10.json) | Alternate spec used by add, enable and disable | `alt selection ["x.sh"], disabled [], default spec untouched null` | UNCALIBRATED niubash 1.5.10 [plugins-guide.md L340-347](../docs/plugins-guide.md#L340-L347) + [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | MATCH |
| [E11](c57-niu-plugin-battery/runs/E11.json) PTY | Loader path relocates writer and reader | `["jade"] / 0` | UNCALIBRATED niubash 1.5.10 [loader.rs L66-82](../crates/niubash-runtime/src/plugins/loader.rs#L66-L82) | MATCH |
| [E12](c57-niu-plugin-battery/runs/E12.json) | NIU_ENV selects loader ahead of BASH_ENV | `"jade\n" / 0` | UNCALIBRATED niubash 1.5.10 [advanced-usage.md L49-75](../docs/src/advanced-usage.md#L49-L75) | MATCH |
| [E13](c57-niu-plugin-battery/runs/E13.json) | BASH_ENV points to generated loader | `"jade\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [E14](c57-niu-plugin-battery/runs/E14.json) | Exported value survives in external process | `"host plugin\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [E15](c57-niu-plugin-battery/runs/E15.json) | Unexported plugin setting stays local | `"local\n" / 1` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [E16](c57-niu-plugin-battery/runs/E16.json) | Plugin unsets inherited setting | `"unset\n" / 1` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [E17](c57-niu-plugin-battery/runs/E17.json) | Plugin prepends tool directory to PATH | `"fresh\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [E18](c57-niu-plugin-battery/runs/E18.json) PTY | OMB theme and plugin array visible in manager entry | `["storm:rain", "live"] / 0` | UNCALIBRATED niubash 1.5.10 [advanced-usage.md L469-512](../docs/src/advanced-usage.md#L469-L512) + [plugins-guide.md L37-59](../docs/plugins-guide.md#L37-L59) | MATCH |
| [E19](c57-niu-plugin-battery/runs/E19.json) | Plugin passes an empty export to child | `"\n" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [E20](c57-niu-plugin-battery/runs/E20.json) PTY | Switch set in rc is too late for current startup | `["jade"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | MATCH |
| [E21](c57-niu-plugin-battery/runs/E21.json) PTY | OMB root and theme source exported before entry | `["$SRC/oh-my-bash:omb", "live"] / 0` | UNCALIBRATED niubash 1.5.10 [descriptors.rs L91-99,182-195](../crates/niubash-runtime/src/plugins/descriptors.rs#L91-L99) | MATCH |
| [E22](c57-niu-plugin-battery/runs/E22.json) PTY | Bash-it overrides inherited root for child processes | `["$SRC/bash-it", "live"] / 0` | UNCALIBRATED niubash 1.5.10 [descriptors.rs L91-99,245-252](../crates/niubash-runtime/src/plugins/descriptors.rs#L91-L99) | MATCH |
| [E23](c57-niu-plugin-battery/runs/E23.json) | Imported collection visible only under alternate root | `visible true, isolated false` | UNCALIBRATED niubash 1.5.10 [plugins.md L102-128,201-202](../docs/src/plugins.md#L102-L128) | MATCH |
| [E24](c57-niu-plugin-battery/runs/E24.json) PTY | Loader switch leaves explicit dot sourcing available | `["jade"] / 0` | UNCALIBRATED niubash 1.5.10 [loader.rs L158-163](../crates/niubash-runtime/src/plugins/loader.rs#L158-L163) | MATCH |

### Interactive completion

| Record | Probe | Niubash observation | UNCALIBRATED reference | Verdict |
|---|---|---|---|---|
| [T01](c57-niu-plugin-battery/runs/T01.json) PTY | Unique word | `["1:ochre"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T02](c57-niu-plugin-battery/runs/T02.json) PTY | Longest common prefix of two words | `["1:magn"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T03](c57-niu-plugin-battery/runs/T03.json) PTY | No matching word | `["1:zz"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T04](c57-niu-plugin-battery/runs/T04.json) PTY | Unique long option | `["1:--paint"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T05](c57-niu-plugin-battery/runs/T05.json) PTY | Unique word inserts space before next token | `["2:blue x"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T06](c57-niu-plugin-battery/runs/T06.json) PTY | Nospace appends literal text | `["1:bluex"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T07](c57-niu-plugin-battery/runs/T07.json) PTY | Prefix and suffix added | `["1:preindigoend"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T08](c57-niu-plugin-battery/runs/T08.json) PTY | Filter removes a competing word | `["1:celery"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T09](c57-niu-plugin-battery/runs/T09.json) PTY | Late expansion of environment in word list | `["1:viridian"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T10](c57-niu-plugin-battery/runs/T10.json) PTY | Function supplies single reply | `["1:carmine"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T11](c57-niu-plugin-battery/runs/T11.json) PTY | COMP_CWORD at second argument | `["2:a idx2"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T12](c57-niu-plugin-battery/runs/T12.json) PTY | COMP_WORDS previous argument | `["2:lime xlime"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T13](c57-niu-plugin-battery/runs/T13.json) PTY | Callback argv includes command, current, previous | `["2:wet q-ink-wet"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T14](c57-niu-plugin-battery/runs/T14.json) PTY | Live COMP_POINT and COMP_LINE length | `["1:p5-5"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T15](c57-niu-plugin-battery/runs/T15.json) PTY | Completion invocation type and key | `["1:k0-0"] / 0`<br>Ref `["1:k9-9"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | **DIVERGENCE** |
| [T16](c57-niu-plugin-battery/runs/T16.json) PTY | Callback compopt suppresses separator | `["1:blue+"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T17](c57-niu-plugin-battery/runs/T17.json) PTY | Callback delegates filtering to compgen | `["1:ebony"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T18](c57-niu-plugin-battery/runs/T18.json) PTY | Function returns a candidate containing a space | `["2:wet paint"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T19](c57-niu-plugin-battery/runs/T19.json) PTY | Callback returns no candidates | `["1:xy"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T20](c57-niu-plugin-battery/runs/T20.json) PTY | Completion from external command | `["4:pink ink pi ink"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T21](c57-niu-plugin-battery/runs/T21.json) PTY | Rc replaces plugin compspec | `["1:onion"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T22](c57-niu-plugin-battery/runs/T22.json) PTY | Removed spec no longer contributes | `["1:bl"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T23](c57-niu-plugin-battery/runs/T23.json) PTY | Plugin function name at command position | `["command"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T24](c57-niu-plugin-battery/runs/T24.json) PTY | Compspec on a plugin alias | `["1:silver"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T25](c57-niu-plugin-battery/runs/T25.json) PTY | Open double quote during completion | `["1:lemon", "    1  ink lemon "] / 0`<br>Ref `["1:lemon", "    1  ink \"lemon\" "] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | **DIVERGENCE** |
| [T26](c57-niu-plugin-battery/runs/T26.json) PTY | Cursor moved back before suffix | `["2:berry x"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T27](c57-niu-plugin-battery/runs/T27.json) PTY | Default compspec when named spec absent | `["1:thistle"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T28](c57-niu-plugin-battery/runs/T28.json) PTY | Function plus static list share common prefix | `["1:cer"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T29](c57-niu-plugin-battery/runs/T29.json) PTY | Candidate list and submitted stem after two Tabs | `["1:peri"] / 0 list ["peridot", "periwinkle"]`<br>Ref `["1:peri"] / 0 list []` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | **DIVERGENCE** |
| [T30](c57-niu-plugin-battery/runs/T30.json) PTY | Complete shell variable introduced by plugin | `["1:rain"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T31](c57-niu-plugin-battery/runs/T31.json) PTY | Select accepts first choice then executes | `["1:quartz"] / 0` | UNCALIBRATED niubash 1.5.10 [completion.md L12-58,80-99](../docs/src/completion.md#L12-L58) | MATCH |
| [T32](c57-niu-plugin-battery/runs/T32.json) PTY | Cycle advances to second choice | `["1:quince"] / 0` | UNCALIBRATED niubash 1.5.10 [completion.md L12-58,80-99](../docs/src/completion.md#L12-L58) | MATCH |
| [T33](c57-niu-plugin-battery/runs/T33.json) PTY | Select wraps at end of grid | `["1:quartz"] / 0` | UNCALIBRATED niubash 1.5.10 [completion.md L12-58,80-99](../docs/src/completion.md#L12-L58) | MATCH |
| [T34](c57-niu-plugin-battery/runs/T34.json) PTY | Insert first Tab extends shared stem | `["1:qu"] / 0` | UNCALIBRATED niubash 1.5.10 [completion.md L12-58,80-99](../docs/src/completion.md#L12-L58) | MATCH |

### Restarts and activation

| Record | Probe | Niubash observation | UNCALIBRATED reference | Verdict |
|---|---|---|---|---|
| [R01](c57-niu-plugin-battery/runs/R01.json) PTY | Install, enable, disable, re-enable one command | `[""] / 0 → ["1:sap"] / 0 → [""] / 0 → ["1:sky"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) + [plugins-quickref.md L34-38](../docs/plugins-quickref.md#L34-L38) | MATCH |
| [R02](c57-niu-plugin-battery/runs/R02.json) PTY | Disabling one script retains its sibling | `["a-b"] / 0 → ["-b"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) + [plugins-quickref.md L34-38](../docs/plugins-quickref.md#L34-L38) | MATCH |
| [R03](c57-niu-plugin-battery/runs/R03.json) PTY | Whole source disable drops declaration, retains tree | `["jade"] / 0 → ["none"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) + [plugins-quickref.md L34-38](../docs/plugins-quickref.md#L34-L38) | MATCH |
| [R04](c57-niu-plugin-battery/runs/R04.json) PTY | Same enable twice loads exactly once on each start | `["loaded", "live"] / 0 → ["loaded", "live"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) + [plugins-quickref.md L34-38](../docs/plugins-quickref.md#L34-L38) | MATCH |
| [R05](c57-niu-plugin-battery/runs/R05.json) PTY | Disable one completion and restore after restart | `["1:cantaloupe"] / 0 → ["1:can"] / 0 → ["1:cantaloupe"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) + [plugins-quickref.md L34-38](../docs/plugins-quickref.md#L34-L38) + [completion.md L60-72](../docs/src/completion.md#L60-L72) | MATCH |
| [R06](c57-niu-plugin-battery/runs/R06.json) PTY | Loader switch is reversible without resync | `["jade"] / 0 → ["none"] / 0 → ["jade"] / 0` | UNCALIBRATED niubash 1.5.10 [loader.rs L158-163](../crates/niubash-runtime/src/plugins/loader.rs#L158-L163) | MATCH |
| [R07](c57-niu-plugin-battery/runs/R07.json) PTY | Remove legacy block to resume next startup | `["legacy"] / 0 → ["plugin", "jade"] / 0` | UNCALIBRATED niubash 1.5.10 [getting-started.md L172-197](../docs/src/getting-started.md#L172-L197) | MATCH |
| [R08](c57-niu-plugin-battery/runs/R08.json) PTY | Add oh-my-bash layout without enable | `["manager", "live"] / 0`<br>Ref `["live"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | **DIVERGENCE** |
| [R09](c57-niu-plugin-battery/runs/R09.json) PTY | Add bash-it layout without enable | `["manager", "live"] / 0`<br>Ref `["live"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | **DIVERGENCE** |
| [R10](c57-niu-plugin-battery/runs/R10.json) PTY | Add bash-completion layout without enable | `["manager", "live"] / 0`<br>Ref `["live"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | **DIVERGENCE** |
| [R11](c57-niu-plugin-battery/runs/R11.json) PTY | Explicit manager enable, disable, re-enable | `["manager", "live"] / 0 → ["live"] / 0 → ["manager", "live"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) + [plugins-quickref.md L34-38](../docs/plugins-quickref.md#L34-L38) + [advanced-usage.md L469-512](../docs/src/advanced-usage.md#L469-L512) | MATCH |
| [R12](c57-niu-plugin-battery/runs/R12.json) PTY | OMB plugin array updates across restarts | `["plugins:rain", "live"] / 0 → ["plugins:", "live"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) + [plugins-quickref.md L34-38](../docs/plugins-quickref.md#L34-L38) + [plugins-guide.md L50-65](../docs/plugins-guide.md#L50-L65) | MATCH |
| [R13](c57-niu-plugin-battery/runs/R13.json) PTY | Changing package selection in bpkg source | `["jade"] / 0 → ["blue"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) + [plugins-quickref.md L34-38](../docs/plugins-quickref.md#L34-L38) + [plugins-guide.md L50-65](../docs/plugins-guide.md#L50-L65) | MATCH |
| [R14](c57-niu-plugin-battery/runs/R14.json) PTY | Plugin verbs preserve existing rc bytes across launches | `["rc", "jade"] / 0 → ["rc", "none"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) + [plugins-quickref.md L34-38](../docs/plugins-quickref.md#L34-L38) | MATCH |
| [R15](c57-niu-plugin-battery/runs/R15.json) PTY | Disable exported variable after two clean sessions | `["plum"] / 0 → ["plum"] / 0 → [""] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) + [plugins-quickref.md L34-38](../docs/plugins-quickref.md#L34-L38) | MATCH |
| [R16](c57-niu-plugin-battery/runs/R16.json) PTY | Spec removal and prune after restart | `["jade"] / 0 → ["none"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins-guide.md L143-157](../docs/plugins-guide.md#L143-L157) + [plugins.md L39-57](../docs/src/plugins.md#L39-L57) + [plugins-quickref.md L34-38](../docs/plugins-quickref.md#L34-L38) | MATCH |
| [R17](c57-niu-plugin-battery/runs/R17.json) PTY | Silent bootstrap leaves unsynced edit pending | `["none"] / 0 → ["jade"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins-guide.md L143-161](../docs/plugins-guide.md#L143-L161) + [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | MATCH |
| [R18](c57-niu-plugin-battery/runs/R18.json) PTY | Disable hides a plugin alias on next start | `["violet"] / 0 → [""] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) + [plugins-quickref.md L34-38](../docs/plugins-quickref.md#L34-L38) | MATCH |
| [R19](c57-niu-plugin-battery/runs/R19.json) PTY | Disable and restore Bash-it enabled entry | `["jade"] / 0 → ["none"] / 0 → ["jade"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) + [plugins-quickref.md L34-38](../docs/plugins-quickref.md#L34-L38) + [plugins-guide.md L50-65](../docs/plugins-guide.md#L50-L65) | MATCH |
| [R20](c57-niu-plugin-battery/runs/R20.json) PTY | Failed plugin removed while good command remains | `["failed", "1:wet"] / 0 → ["1:wet"] / 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) + [plugins-quickref.md L34-38](../docs/plugins-quickref.md#L34-L38) | MATCH |

### Reduced runs and controls

| Record | Probe | Niubash observation | UNCALIBRATED reference | Verdict |
|---|---|---|---|---|
| [F06-direct](c57-niu-plugin-battery/reduced/F06-direct.json) | Source bare if directly | `"" + stderr (unexpected end of file from 'if' command on line 1) / 2`<br>Ref `"" + stderr (unexpected end of file) / 2` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | **DIVERGENCE** |
| [F06-empty](c57-niu-plugin-battery/reduced/F06-empty.json) | Empty plugin | `"" / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | MATCH |
| [F06-if](c57-niu-plugin-battery/reduced/F06-if.json) | Plugin containing only if | `"" + stderr (unexpected end of file from 'if' command on line 1) / 2`<br>Ref `"" + stderr (unexpected end of file) / 2` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) | **DIVERGENCE** |
| [R08-entry](c57-niu-plugin-battery/reduced/R08-entry.json) PTY | Manager fingerprint only | `startup records ["x"], exit 0`<br>Ref `startup records [], exit 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | **DIVERGENCE** |
| [R08-wild](c57-niu-plugin-battery/reduced/R08-wild.json) PTY | Same body as ordinary file | `startup records [], exit 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | MATCH |
| [R09-entry](c57-niu-plugin-battery/reduced/R09-entry.json) PTY | Manager fingerprint only | `startup records ["x"], exit 0`<br>Ref `startup records [], exit 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | **DIVERGENCE** |
| [R09-wild](c57-niu-plugin-battery/reduced/R09-wild.json) PTY | Same body as ordinary file | `startup records [], exit 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | MATCH |
| [R10-entry](c57-niu-plugin-battery/reduced/R10-entry.json) PTY | Manager fingerprint only | `startup records ["x"], exit 0`<br>Ref `startup records [], exit 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | **DIVERGENCE** |
| [R10-wild](c57-niu-plugin-battery/reduced/R10-wild.json) PTY | Same body as ordinary file | `startup records [], exit 0` | UNCALIBRATED niubash 1.5.10 [plugins.md L39-57](../docs/src/plugins.md#L39-L57) | MATCH |
| [T15-key](c57-niu-plugin-battery/reduced/T15-key.json) PTY | COMP_KEY alone | `["0"] / 0`<br>Ref `["9"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | **DIVERGENCE** |
| [T15-literal](c57-niu-plugin-battery/reduced/T15-literal.json) PTY | Literal reply 9 | `["9"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T15-type](c57-niu-plugin-battery/reduced/T15-type.json) PTY | COMP_TYPE alone | `["0"] / 0`<br>Ref `["9"] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | **DIVERGENCE** |
| [T25-plain](c57-niu-plugin-battery/reduced/T25-plain.json) PTY | Without opening quote | `["    1  i x "] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T25-quote](c57-niu-plugin-battery/reduced/T25-quote.json) PTY | Opening double quote, one-letter word | `["    1  i x "] / 0`<br>Ref `["    1  i \"x\" "] / 0` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | **DIVERGENCE** |
| [T29-tabs1](c57-niu-plugin-battery/reduced/T29-tabs1.json) PTY | One Tab | `["q"] / 0 list []` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
| [T29-tabs2](c57-niu-plugin-battery/reduced/T29-tabs2.json) PTY | Two Tabs | `["q"] / 0 list ["qx", "qy"]`<br>Ref `["q"] / 0 list []` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | **DIVERGENCE** |
| [T29-tabs3](c57-niu-plugin-battery/reduced/T29-tabs3.json) PTY | Three Tabs | `["q"] / 0 list ["qx", "qy"]` | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / Readline 0x0802 (string 8.1) | MATCH |
