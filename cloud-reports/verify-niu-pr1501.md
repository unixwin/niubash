# Independent verification of niubash PR #1501

**PARTIAL.** The PR fixes first-Tab listing and width zero. In this environment, niu went from **804 to 1,484 passes (+680)** on the same 2,248 bash-completion cases. The size of the improvement held here, though the exact totals differed from the PR description.

**I would fix the terminal width regression before merging.** With paging disabled, the head prints 48 columns of candidates on a 32-column terminal where main and GNU both fit the list. This happens even when first-Tab listing is disabled (N11). Width 10 also differs from GNU on an exact field boundary (N1). Two previously passing suite cases reliably errored on the head. All tests in the changed Rust files passed on both revisions.

## Completion suite

I ran the vendored suite through the unchanged Rubash matrix runner, relay, inputrc and assertions. [suite.py](verify-niu-pr1501/suite.py) calls the runner with three workers per niu build and five for the source-built GNU reference. It validates every ID against the fixture inventory, taking only IDs from the existing ledger. I did not run a separate Rubash shell leg.

| Build | Pass | Failure | Error | Skip | Xfail | Fail or error where GNU passed |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Main | 804 | 821 | 4 | 600 | 19 | 808 |
| PR head | 1,484 | 137 | 8 | 600 | 19 | 134 |
| GNU Bash 5.3.20(1)-release | 1,606 | 8 | 17 | 601 | 16 | — |

The [per-ID results](verify-niu-pr1501/suite.tsv) use the suite's JUnit reduction. It counts an unexpected pass as a pass, keeps the worse outcome across duplicate fixture phases and prefers an error over a failure for the same ID. Each row of the table therefore sums to 2,248 unique IDs. The raw pytest phase totals can differ.

- 682 failures or errors became passes, 802 passes held, 143 failures or errors remained and two passes became errors. All skip and xfail IDs stayed unchanged.
- Of the 808 main failures or errors where GNU passed, 665 had the literal diagnostic `<CompletionResult []>`. Of those, 619 passed on the head. The ledger flags such diagnostics with `main_empty` and `head_empty`. An empty result alone cannot identify the cause.
- Of 145 head failures or errors, GNU passed 134 and also failed or errored on 11. For example, `Test7z::test_3` still returned backspaces before a directory name, and `TestComplete::test_2` still returned an empty completion.

**Repeatability.** The first main suite run overlapped Rust compilation. I repeated it without a concurrent build, using the same binary, runner and worker count. All 2,248 per-ID verdicts matched, including the failure versus error distinction. The ledger above preserves the first run. Two empty-result flags changed on repeat. `TestUnitInitialize::test_redirect_2[&>]` went from `[]` to `['oo']` and `test_redirect_3[<]` did the reverse. Both failed on both main runs and passed on the head. The net improvement and the empty-result counts were unchanged.

### Regressions checked independently

I used [isolate.py](verify-niu-pr1501/isolate.py) to run each ID twice per build, each time in a fresh pytest process and home with the same relay. [All 12 isolated results](verify-niu-pr1501/reruns.tsv) are separate from the suite totals.

| Test | Full runs, main → head | Isolated outcomes and diagnostic |
| --- | --- | --- |
| `TestComplete::test_1` | Pass → error | Both main runs passed. Both head runs exposed `p -- complete &>/dev/null` before the options. GNU passed in the full run |
| `TestRsync::test_1` | Pass → error | Both main runs passed. Both head runs reported `_comp_xfunc_scp_compgen_local_files: command not found` alongside the list. GNU also reported a missing helper in the full run |
| `TestUnitCompgenVariables::test_hash_prefix` | Pass → pass | All four isolated runs returned `<CompletionResult []>` instead of `ar}`. The outcome depends on context here. I found no head-only regression for this case |

## What I compared

I read the [PR description](https://github.com/unixwin/niubash/pull/1501) and the complete three-dot diff after fetching both refs. The fetched main was also the merge base. The head is one commit ahead. It changes the GNU menu, editor construction, their two test files and the completion guide. There are no moves or splits, so a moved-line multiset check does not apply.

| Input | Revision |
| --- | --- |
| Current main | `9432a81c366baecc0e9d732aca37cac77cfb7b69` |
| PR head | `2c8d723f7b5dc8b9322b964d43c1b28a13c49a75` |
| Local Rubash for both builds | `305f14c0d43e6380fdd6825da6b3515f0367f0a2` |
| Locked Ruline | `ff34aee5504e490842b813bab2f2c32570d76610` |
| GNU Bash reference source | `9c465866b7d849378369ef700cbe2965aa9691e3` |
| Vendored bash-completion 2.18.0 upstream tree | `d8c6a0a722977ac412945cd27bd54e50eafc62d2` |

I used the fetched main and PR head. The Rubash revision named in the PR body declares version 1.5.9. Both fetched manifests require 1.5.10. I kept the same clean sibling checkout for both builds. A Git diff against `663b7b7ec` showed no changes to the vendored suite, the matrix script, the chain runner or the relay. All counts in this report come from runs on this host.

The host ran Debian 13 on x86-64, rustc 1.101.0, Cargo 1.101.0 and Python 3.12.14. The test environment used pytest 9.2.0, pytest-xdist 3.9.0 and pexpect 4.9.0. I compiled **GNU Bash 5.3.20(1)-release (x86_64-pc-linux-gnu)** from an archive of the pinned submodule for all GNU comparisons. The system GNU Bash 5.2.37(1)-release (x86_64-pc-linux-gnu), **UNCALIBRATED**, served only as a command runner.

## Rust test files and full runtime

I ran [runtime.sh](verify-niu-pr1501/runtime.sh) with the repository's single test thread, the locked workspace and the two module filters that own the changed files. Each row below is a separate test invocation. [Runtime results](verify-niu-pr1501/runtime.txt) include the named tests and both failure lists.

| Scope | Main pass | Fail | Ignored | Head pass | Fail | Ignored |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `completion/gnu_menu_tests.rs` | 34 | 0 | 0 | 36 | 0 | 0 |
| `repl_tests.rs` | 140 | 0 | 0 | 140 | 0 | 0 |
| Full `niubash-runtime --lib` | 1,134 | 12 | 4 | 1,136 | 12 | 4 |

Both new tests passed. The adjusted `issue832_every_completion_style_raises_the_menu_open_flag` also passed on both builds. The complete library returned exit 101 on each. I compared the sorted failure IDs from libtest's final summaries with `cmp`. They were identical across revisions, covering three file association tests, two Git prompt tests, a distro test, two plugin fetch timeout tests, two jobs tests and two Git Credential Manager path tests. No failures were in the changed modules.

`cargo fmt --check -p niubash` and `sh scripts/check-rename-clean.sh` passed on both trees. `git diff --check` passed for the PR. This verification covers Linux PTYs only. Windows and ConPTY were not exercised.

## Direct terminal evidence

I ran [probes.py](verify-niu-pr1501/probes.py) on the freshly built main binary before checking out the PR head in a detached worktree. I rebuilt there and ran the same inputs on the head binary. Each niu run covered 27 cases and 48 key responses after command entry. A second full capture on each build was byte-identical to its first (`cmp`). The GNU reference covered the 26 applicable cases. The inline preset is niu-specific.

The [main](verify-niu-pr1501/main.txt), [head](verify-niu-pr1501/head.txt) and [GNU](verify-niu-pr1501/gnu.txt) files contain literal Python byte strings for input and output, including startup, settings, escape sequences, whitespace, Enter and redraws. Each `=>` records a single write and the combined PTY response. No relay or ANSI filtering was used. [compare.py](verify-niu-pr1501/compare.py) checks the key sequences against the cases and measures the output. Run it with `python3 -B` to inspect the saved data.

Each case uses a fresh home, `--norc`, `PS1=/@`, `TERM=dumb`, `LC_ALL=C.UTF-8`, a 24×240 PTY and `NIU_COMPLETION_STYLE=gnu` unless noted. The setup defines a function that prints submitted arguments, registers the specified `complete -W` list and saves `bind -v`. The selected bind rows were identical on both niu builds in every case. The baseline settings for the probes came from the suite's inputrc.

```text
set show-all-if-ambiguous on
set bell-style none
set completion-query-items -1
set page-completions off
set completion-display-width 0
```

### First Tab and width zero

For A1, `complete -W 'foo bar' testcmd` followed by `b'testcmd '` and separate `b'\t'` writes produced these unabridged key responses.

```text
main Tab 1  b'\x1b[0m\x1b[?25l\x1b[24;1H\x1b[24;1H\x1b[J/@testcmd \x1b[?25h'
main Tab 2  b'\x1b[0m\x1b[?25l\x1b[24;1H\r\n\x1b[23;1H\x1b[J/@testcmd \x1b[24;1H\x1b[Jbar  foo\x1b[?25h'
head Tab 1  b'\r\nbar\r\nfoo\r\n/@\x1b[0m\x1b[?25l\x1b[24;1H\x1b[24;1H\x1b[J/@testcmd \x1b[?25h'
head Tab 2  b'\r\nbar\r\nfoo\r\n/@\x1b[0m\x1b[?25l\x1b[24;1H\x1b[24;1H\x1b[J/@testcmd \x1b[?25h'
GNU  Tab 1  b'\r\nbar\r\nfoo\r\n/@testcmd '
```

The head emits both candidates in the right order above the prompt. It still sends editor controls and two prompt markers in the raw stream. A working completion list does not imply identical terminal bytes.

| Case and input | Current main | PR head |
| --- | --- | --- |
| A1 · bare argument, two Tabs | Repaint only, then one painted row | Two sequential rows once per Tab. Enter submits an empty argument list |
| A2 · `foo1 foo2`, typed `f` | Grows to `foo`, no list | Grows to `foo`, lists both and submits `<foo>` |
| A3 · same words, typed `foo` | Unchanged, no list | Lists both, submits `<foo>` |
| A4 · `ant bee cat dog eel`, width 11 | No list | Three rows, `ant  dog`, `bee  eel`, `cat`. GNU pads the last row with two extra spaces |
| A5 · show-all off, width 0 | Second Tab puts both words on one row | Second Tab prints two rows. First Tab stays quiet on both |
| A6 · `foo000` through `foo109` | Grows to `foo`, then paints 110 matches on four rows | Both Tabs print all 110 in ascending order, one per row |
| A7 · paging on | No first list | Painter places two rows under the input |
| A8 · query limit 2, two matches | No first list | Two painted rows. GNU asks for confirmation |
| A9 · query limit 3, two matches | No first list | Two rows above the prompt |
| A10 · menu defaults, bell disabled | Second Tab paints one row | Identical to main |
| A11 · typed `x`, no match | No list, submits `<x>` | Identical to main |
| A12 · typed `b`, lone match | Inserts `bar `, submits `<bar>` | Identical to main |

### Width regression and GNU boundary

**N11 is a regression with first-Tab listing turned off.** Set the PTY to 32 columns, use `completion-display-width -1`, leave paging off and register `w00` through `w19`. Type `testcmd w` and press Tab twice. All three shells keep the first Tab quiet. Main and GNU each put five names on each of four rows. The PR emits two rows of ten, with a visible span of 48 columns on a 32-column terminal. That span exceeds the PTY width by 16 columns. These are the exact bytes of the two candidate rows on the head, excluding the surrounding prompt and repaint.

```text
b'w00  w02  w04  w06  w08  w10  w12  w14  w16  w18\r\nw01  w03  w05  w07  w09  w11  w13  w15  w17  w19'
```

The following controls use the same 20 names, with show-all enabled and the input `testcmd `. Main only inserted `w` on the first Tab in each case. Counts describe the emitted rows before terminal wrapping.

| Case | PTY columns | Display width | Head items per row | GNU items per row |
| --- | ---: | ---: | --- | --- |
| N2 | 32 | −1 | 10, 10 | 5, 5, 5, 5 |
| N3 | 240 | 101 | 10, 10 | 20 |
| N4 | 32 | 101 | 10, 10 | 5, 5, 5, 5 |
| N12 · paging on | 32 | 101 | 5, 5, 5, 5 | 5, 5, 5, 5 |

The difference between N4 and N12 points to the new sequential output path. In [gnu_menu.rs at the tested head](https://github.com/unixwin/niubash/blob/2c8d723f7b5dc8b9322b964d43c1b28a13c49a75/crates/niubash-runtime/src/completion/gnu_menu.rs#L705-L718), `list_matches` prints `menu_string` immediately and deactivates the menu. Line 931 uses the cached column count. It starts at 80 (line 159) and updates at paint time (line 901). [Ruline updates active menus](https://github.com/unixwin/ruline/blob/ff34aee5504e490842b813bab2f2c32570d76610/src/engine.rs#L6081-L6096). The transcript can therefore format the list before the painter supplies the real width. Read the current terminal width before printing and add narrow and wide PTY tests for both first and second Tab.

**N1 isolates a separate exact-fit difference.** With A4's words and width 10, the PR emits the same three rows as at width 11. GNU emits five single-item rows. Main shows no first list at either width. The existing `column_layout` at lines 201–210 uses integer division. GNU Readline's `lib/readline/complete.c` lines 1631–1644 reduce the column count when multiple fields fit exactly. This formula predates the PR and now affects explicit widths.

### Other neighboring behaviors

| Case | Observation |
| --- | --- |
| N5 · Meta-? on `testcmd f` | Both leave `f` intact. The head paints two rows instead of one. Enter dismisses the painted list on both niu builds |
| N6 · three Ctrl-B presses in `testcmd f zz` | Both submit `<foo>` then `<zz>`. Only the head lists both matches on Tab |
| N7 · switch show-all from off to on with `bind` after startup | Both report on. Only the head lists on the next first Tab |
| N8 · inline style | Byte-identical cycling from `bar` to `foo` |
| N9 · Tab, then `b`, Tab, Enter | The head lists initially. Both narrow to `bar` and submit it |
| N10 · `aaa 界a bbb 界b`, width 11 | Main shows no list. The head and GNU both display `aaa  界a` and `bbb  界b` |
| N13 · query limit 100 with 110 names | Main shows no first list. The head paints `foo000` through `foo022` (23 rows). GNU asks to display all 110 |
| N14 · query limit 0 with 110 names | Main shows no first list. Both the head and GNU print all 110 in order |
| N15 · defaults, typed `f`, three Tabs | Both niu builds grow to `foo`, list on Tab two and keep the list on Tab three. GNU first lists on Tab three |

The lack of a yes/no prompt at a positive threshold is the fallback described in the PR. I treated it as an explicit limitation. N11 is a separate regression in previously working width handling.

## Reproduction

Run from the niubash checkout containing this report with the listed Rubash checkout at `../rubash` and its Bash submodule initialized. The commands use separate worktrees to keep both source revisions available and reuse locked build dependencies. The two niu binaries are saved separately before testing. The last commands repeat the main suite in a fresh directory and compare the verdicts by ID.

```sh
set -eu
if [ -f "$HOME/.cargo/env" ]; then . "$HOME/.cargo/env"; fi
v="$PWD/cloud-reports/verify-niu-pr1501"
base=9432a81c366baecc0e9d732aca37cac77cfb7b69
pr=2c8d723f7b5dc8b9322b964d43c1b28a13c49a75
git fetch origin main
git fetch origin pull/1501/head
git diff "$base...$pr"
o=$(mktemp -d "$PWD/../verify1501.XXXXXX")
o=$(cd "$o" && pwd)
python3 -m venv "$o/venv"
py="$o/venv/bin/python"
"$py" -m pip install pytest==9.2.0 pexpect==4.9.0 pytest-xdist==3.9.0
mkdir "$o/gnu"
git -C ../rubash/third_party/bash archive 9c465866 | tar -x -C "$o/gnu"
(cd "$o/gnu" && ./configure --without-bash-malloc --disable-nls && make -j2 bash)
"$py" "$v/probes.py" "$o/gnu/bash" --gnu-bash > "$o/gnu.txt"
"$py" "$v/suite.py" gnu "$o/results" "$o/gnu/bash" --jobs 5
export CARGO_PROFILE_DEV_OPT_LEVEL=1 CARGO_PROFILE_DEV_DEBUG=0
export CARGO_TARGET_DIR="$o/target"
for leg in main head; do
    rev=$base
    if [ "$leg" = head ]; then rev=$pr; fi
    tree="$o-$leg"
    git worktree add --detach "$tree" "$rev"
    (cd "$tree" && cargo build --locked --bin niu)
    mkdir "$o/$leg"
    cp "$CARGO_TARGET_DIR/debug/niu" "$o/$leg/niu"
    "$py" "$v/probes.py" "$o/$leg/niu" > "$o/$leg.txt"
    (cd "$tree" && sh "$v/runtime.sh" "$o/$leg-tests")
    "$py" "$v/suite.py" "$leg" "$o/results" "$o/$leg/niu"
done
"$py" -B "$v/compare.py" "$o"
"$py" "$v/suite.py" join "$o/results"
"$py" "$v/isolate.py" "$o/results" "$o/main/niu" "$o/head/niu"
"$py" "$v/suite.py" main "$o/repeat" "$o/main/niu"
for run in results repeat; do
    cut -f1-3 "$o/$run/main/niu/bash-completion-verdicts.tsv" > "$o/$run.ids"
done
cmp "$o/results.ids" "$o/repeat.ids"
```
