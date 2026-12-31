# C107 · Recovery of C46 · Niubash startup

**Successor branch** `codex/c107-recover-c46`. Neither Git nor the GitHub branch and commit lookups resolved `unixwin/niubash:codex/c46-niu-clusters-fg`. With no parent commit to continue, I used `9432a81c366baecc0e9d732aca37cac77cfb7b69`, the common Niubash baseline of C44, C45, C47, C48 and C86. All prototypes require captain review.

**Reconstructed scope** — C46 was to isolate two startup divergences, explain the cause of each, design and prototype fixes and check them against GNU Bash. The assignment of symptoms to letters is still missing.

| Requested cluster | Recoverable definition |
| --- | --- |
| F | A Niubash startup divergence. No surviving input found that identifies its trigger, route or expected behavior. |
| G | A second Niubash startup divergence. No surviving input found that identifies its trigger, route or expected behavior. |

**Disposition** — C46 remains unverified. The two independent C86 findings below matched GNU Bash 5.3.20 on all 36 focused probes with both patches, up from 17 on the baseline. Two adjacent limits still diverge. No changes are active in the product sources.

## Recovery evidence

The checkout started clean at the baseline. Before publishing this successor I ran the following from the Niubash root.

```sh
git ls-remote --exit-code origin refs/heads/codex/c46-niu-clusters-fg
git fetch origin refs/heads/codex/c46-niu-clusters-fg
git fetch --no-tags origin 'refs/heads/*:refs/remotes/origin/*'
git log --all -i --oneline --grep='\bc46\b\|clusters\? [FG]\b\|startup cluster\|clusters-fg'
git log --all --format= --name-only -- cloud-reports/ | sort -u
git fsck --no-reflogs --unreachable
```

The first lookup returned no rows and status 2. The exact fetch reported `fatal: couldn't find remote ref refs/heads/codex/c46-niu-clusters-fg`. I checked all 313 advertised heads, the history of report paths, local reflogs and unreachable objects. No C46 commit, design, script, transcript or partial prototype surfaced. GitHub's commit lookup returned 422 for the branch name. The GitHub Actions branch query returned zero runs.

I recorded [60 activity rows](c107-recover-c46/activity.tsv) from the [repository activity](https://github.com/unixwin/niubash/activity) pages spanning 2026-12-31 05:59:52–15:07:06 UTC. They cover the reported 21:33 launch if CST means UTC+8. They show creation of C44 at 13:44:58, C45 at 13:47:31, C47 at 13:49:30 and C48 at 13:55:25 UTC. The [C46 filter](https://github.com/unixwin/niubash/activity?ref=codex%2Fc46-niu-clusters-fg) returned an empty list and a null current object ID. This establishes what was visible during recovery. It cannot establish the fate of a previous push.

These adjacent reports share the same merge base, verified with `git merge-base`. The descriptions below are from those reports.

| Source | Assigned symptoms |
| --- | --- |
| [C44](https://github.com/unixwin/niubash/blob/de7d606098380e3f23bff0b35b720cb833e06cf5/cloud-reports/c44-niu-clusters-bc.md) | B and C cover bare and option-led script operands and arguments during startup. |
| [C45](https://github.com/unixwin/niubash/blob/11f60514ddb55f78498c277673b91470d91b2873/cloud-reports/c45-niu-clusters-de.md) | D concerns stdin and source-frame names. E concerns command mode and edits to `BASH_EXECUTION_STRING`. |
| [C47](https://github.com/unixwin/niubash/blob/7b593243d7dcaaab82a6b355f418d60d685cdb1b/cloud-reports/c47-niu-clusters-ij.md) | I covers profile unsets and startup path selection. J covers prompt import and reassignment. |
| [C48](https://github.com/unixwin/niubash/blob/6b72164fbb03a339c6169767e825e57ece4a78f0/cloud-reports/c48-niu-clusters-klmn.md) | K–N cover aliases, startup directories, `-c` operands and option diagnostics. |

None defines F or G. The gap also includes H. A C46 SHA, the original two symptom descriptions or the captain's lettered probe list would resolve the mapping.

## Independent evidence available for review

[C86](https://github.com/unixwin/niubash/blob/e6ba039cae106104009c25d755b6306d838da10c/cloud-reports/c86-fuzz-700000.md) is an invocation and startup differential from the same baseline. Its [compact examples](https://github.com/unixwin/niubash/blob/e6ba039cae106104009c25d755b6306d838da10c/cloud-reports/c86-fuzz-700000/examples.jsonl) include two startup decisions outside the assigned groups above. Lines 8–9 isolate the initial shell level. Lines 18–19 isolate how a forced interactive invocation enters a script file. I used those examples as leads because each has a small reproducer and a specific point in startup where the shells can be compared. **Neither has a documented C46 letter.** The following new runs and patches are independent evidence. They cannot verify C46 completion.

**Comparison shell for every new differential run** — GNU bash, version 5.3.20(1)-release (x86_64-pc-linux-gnu), built here from Rubash's Bash submodule at [9c465866](https://github.com/caomengxuan666/bash-source-mirror/tree/9c465866b7d849378369ef700cbe2965aa9691e3). This is the requested patch level, on native Debian 13 Linux. WSL and Windows were not exercised. No numbers from the sandbox system Bash enter the comparisons.

**Builds** — Niubash 1.5.10 at the common base above, Cargo and rustc 1.101.0, root `Cargo.lock` unchanged. The root path override selected sibling Rubash [305f14c0d43e6380fdd6825da6b3515f0367f0a2](https://github.com/unixwin/rubash/tree/305f14c0d43e6380fdd6825da6b3515f0367f0a2), the same engine as C86. The release pin is a different revision, `ae6bab4bb7b390ee767cba1c9457f844d78c3b97`. To preserve the product tree while the scope is unknown, both prototypes are **stored as unapplied patches** on this branch. I built them in separate scratch checkouts. There was no push to Rubash.

[Probe runner](c107-recover-c46/probes.py) · [Baseline](c107-recover-c46/before.jsonl) · [Level patch alone](c107-recover-c46/level-only.jsonl) · [Reader patch alone](c107-recover-c46/reader-only.jsonl) · [Both patches](c107-recover-c46/after.jsonl)

Each tuple below is `[stdout, stderr, exit status]` in JSON. The streams were captured separately and decoded strictly as ASCII, so `""` is zero bytes and `\n` is one LF. All focused cases use `argv[0]="niu"` for both shells. Each launch gets a fresh directory as cwd, HOME and USERPROFILE. The first JSONL line records the remaining fixed environment and the two version banners. Subsequent rows include the argument vector, environment additions, complete file contents, stdin, both tuples and equality. The runner passes arguments directly without shell interpolation.

### Shell level at entry

The minimal invocation with `SHLVL=-1` in the child environment and no startup file uses the argument vector `["niu","-c","echo $SHLVL"]`.

```sh
echo $SHLVL
```

The first script to see the error can be `BASH_ENV` itself. In `level/early`, set `BASH_ENV=./boot`, keep `SHLVL=-1`, and run `-c 'echo body'` with this one line in `boot`.

```sh
[ "$SHLVL" = 0 ] && exit 18
```

| Probe | Niubash baseline | GNU Bash 5.3.20 | Niubash with level patch |
| --- | --- | --- | --- |
| `level/minus1` | `["1\n","",0]` | `["0\n","",0]` | `["0\n","",0]` |
| `level/early` | `["body\n","",0]` | `["","",18]` | `["","",18]` |
| `level/file` | `["init=1\n1\n","",0]` | `["init=0\n0\n","",0]` | `["init=0\n0\n","",0]` |
| `level/change` | `["init=1\n7\n","",0]` | `["init=0\n7\n","",0]` | `["init=0\n7\n","",0]` |

**Cause and design.** GNU `variables.c:894 initialize_shell_level` calls `variables.c:849 adjust_shell_level(1)`. It parses a signed number, increments it, then applies the lower bound. `general.c:248 valid_number` accepts surrounding C whitespace. In the embedded engine, [fresh_env.rs:240](https://github.com/unixwin/rubash/blob/305f14c0d43e6380fdd6825da6b3515f0367f0a2/src/executor/init/fresh_env.rs#L240) calls [initialize_shell_level](https://github.com/unixwin/rubash/blob/305f14c0d43e6380fdd6825da6b3515f0367f0a2/src/executor/env_helpers_export.rs#L41) before marking the initial exports. Filtering out every negative input before the increment sent `-1` down the malformed-input fallback to 1. Correcting the value in the command body would be too late for `level/early`.

[Level prototype](c107-recover-c46/level.patch) changes only Rubash's `src/executor/env_helpers_export.rs::initialize_shell_level`. Trim C whitespace, parse signed decimal with zero as the default, saturating-add one and clamp the result at zero. Keep the existing fresh-shell guard, export path and later assignments. The high-level warning/reset path in GNU at 1,000 and integer narrowing outside the ordinary range are outside this prototype.

**Regression checks.** All 14 level cases matched with this patch alone, up from 5. The unchanged controls were absent, empty, malformed, zero and positive inputs. The other cases cover negative and whitespace-padded inputs, init file visibility on command, script and stdin routes, early termination, a startup reassignment to 7, and an external `printenv` child. All ten reader mismatches remained with this patch alone.

### Entering a script under forced interactive startup

Create file `f` with the four bytes `exit` (no line terminator) and launch with `["niu","--norc","-i","f"]`. For the login case use `["niu","--noprofile","--login","-i","f"]`. Both commands use the same file.

```sh
exit
```

The interactive probes use separate 24×100 PTYs. Stdin and stderr share a controlling terminal. Stdout goes to a second terminal. Echo and output post-processing are off, so LF stays LF. This distinguishes an interactive invocation from a terminal script descriptor. For noninteractive probes the runner uses pipes.

| Probe | Niubash baseline | GNU Bash 5.3.20 | Niubash with reader patch |
| --- | --- | --- | --- |
| `reader/exit` | `["","exit\n",0]` | `["","",0]` | `["","",0]` |
| `reader/logout` | `["","logout\n",0]` | `["","",0]` | `["","",0]` |
| `reader/diagnostic` | `["","sentinel\nexit\n",5]` | `["","sentinel\n",5]` | `["","sentinel\n",5]` |
| `reader/exit-in-trap` | `["","exit\nexit\n",5]` | `["","",5]` | `["","",5]` |
| `reader/rc-body` | `["init\nbody\n","exit\n",3]` | `["init\nbody\n","",3]` | `["init\nbody\n","",3]` |
| `reader/command` | `["","exit\n",13]` | `["","exit\n",13]` | `["","exit\n",13]` |

**Cause.** GNU `shell.c:1572 open_shell_script` calls `init_interactive_script` at line 1718 for a forced-interactive shell with a non-terminal script descriptor. At lines 1863–1870, `init_noninteractive` clears `interactive`, and `interactive_shell` is restored to 1. The `i` in `$-` still comes from `forced_interactive` (`flags.c:174`). The farewell in `builtins/exit.def:59 exit_builtin` depends on `interactive`. On [Niubash baseline](https://github.com/unixwin/niubash/blob/9432a81c366baecc0e9d732aca37cac77cfb7b69/src/main.rs#L1094), the host runs interactive startup, reads a string and calls `execute_script` without conveying this transition. [Rubash execute_exit](https://github.com/unixwin/rubash/blob/305f14c0d43e6380fdd6825da6b3515f0367f0a2/src/executor/printf_path_builtins.rs#L225) still sees an interactive invocation when evaluating the farewell.

**Design and prototype.** The [Niubash half](c107-recover-c46/reader-niubash.patch) obtains terminal status from the same file handle that supplies the bytes. In `src/main.rs::run_shell_invocation`, after a successful read on the `-i` file route, a non-terminal operand triggers `Session::enter_script_reader`. The [Rubash half](c107-recover-c46/reader-rubash.patch) records that transition in `ShellState::reading_script_file`, initialized to false and preserved by cloning. Only the farewell decision in `execute_exit` consults the new field. It remains set through the EXIT trap. Both API ledgers record the method. This prototype assumes the one-shot host's session lifetime. Reusing the session for a new interactive reader would require a corresponding transition back.

An [earlier experiment](c107-recover-c46/discarded-reader.jsonl) set the existing internal variable `__RUBASH_INTERACTIVE_FLAG_OFF`. That made the value `1` visible to the script and changed an existing parser diagnostic prefix. I discarded that version. The typed field keeps the private-state probe at `["unset\n","",0]` and restores the baseline syntax diagnostic.

**Regression checks.** The reader patch alone matched 22 of 22, up from 12. All nine level differences remained. The file still saw `["himBH\n","",0]` when printing `$-`. The controls include interactive command strings with and without login, an exit from the rc file, explicit and implicit statuses, invalid arguments, redirected stderr, and an absent command. A genuine terminal as the script operand was not tested.

### Focused comparisons and remaining limits

| Exact matches | Baseline | Level only | Reader only | Combined |
| --- | ---: | ---: | ---: | ---: |
| Initial level | 5/14 | 14/14 | 5/14 | 14/14 |
| File reader | 12/22 | 12/22 | 22/22 | 22/22 |
| Total | 17/36 | 26/36 | 27/36 | 36/36 |

I ran two additional probes separately to check the limits of the designs. Both differed before and after. Counting these as well gives **17/38 → 36/38**. [Baseline bytes](c107-recover-c46/before-edges.jsonl) · [Combined bytes](c107-recover-c46/after-edges.jsonl)

- With `SHLVL=999`, Bash warned on stderr and reset the value to 1. Both Niubash builds printed `1000\n` without the warning. These patches address the lower bound only.
- For `foo )` followed by LF in `f` under `--norc -i f`, both Niubash builds emitted a single syntax-error line. Bash included the filename, line number and offending source line. All three exited 2. The prototype does not change parser diagnostics.

## Regression results

### Replay of the C86 invocation corpus

I reran seeds 700000 through 701999 from [C86 at e6ba039c](https://github.com/unixwin/niubash/tree/e6ba039cae106104009c25d755b6306d838da10c/cloud-reports/c86-fuzz-700000) with each build. The [replay wrapper](c107-recover-c46/replay_c86.py) uses the original generator, corpus and runner with the local 5.3.20 executable substituted. C86's runner conservatively labels this native reference **UNCALIBRATED GNU bash, version 5.3.20(1)-release (x86_64-pc-linux-gnu)**. Its Latin-1 output mapping preserves every byte, including embedded NULs. The [audit](c107-recover-c46/audit.py) checked the seed sequence and that all four Bash results for each seed were identical. A second replay of the combined build produced an identical JSONL file.

| Build | Exact matches | Divergences | Changed Niubash tuples vs baseline | Baseline matches lost |
| --- | ---: | ---: | ---: | ---: |
| Baseline | 1,544 | 456 | 0 | 0 |
| Level only | 1,586 | 414 | 50 | 0 |
| Reader only | 1,560 | 440 | 19 | 0 |
| Combined | 1,603 | 397 | 68 | 0 |

The [68 changed cases](c107-recover-c46/c86-changes.jsonl) include **59 new matches and nine cases with remaining differences**. Seed 700621 explains why the combined gain exceeds the sum of the two single gains by one. The level patch changed the startup snapshot from `rc/1` to `rc/0` on stdout. The reader patch removed `exit\n` from stderr. Only the pair matched both streams. All five executions, including Bash, exited 23. No status changed in the 2,000-case corpus.

### GNU Bash upstream fixtures

The [per-fixture results](c107-recover-c46/upstream.tsv) include the runner status, exit code and isolated repeats. The repository requires 86 passes. **That gate remains red.**

| Niubash under test | Pass | Fail | Failures beyond baseline |
| --- | ---: | ---: | --- |
| Baseline | 63 | 23 | None |
| First combined build | 61 | 25 | `run-coproc`, `run-nameref` |
| Rebuilt combined binary | 63 | 23 | None |

The first combined build had a stale Rubash change digest in its version banner (`92ae6391` from reader-only). I forced the build script to rerun with unchanged patched sources. The rebuilt binary reports `818d29af`, matching the Rubash diff digest. The two builds gave identical focused tuples. The main comparisons above use the refreshed build.

On the first combined run, the unexpected output for `run-coproc` differed only in the descriptor pair `61 58` versus `63 60` on lines 1, 3, 6 and 8. For `run-nameref` it was `61` versus `63` on line 201. I ran those two fixtures together three more times each on the baseline and the rebuilt combined binary. All 12 executions passed. A second full run on the rebuilt binary matched the baseline fixture by fixture, including a pass for `run-invocation`. These checks did not establish the cause of the intermittent differences.

I compiled `support/{recho,zecho,printenv,xcase}.c` into the Bash tree's `tests/` directory with `cc -O2`. I used the local 5.3.20 executable to run `scripts/run-bash-upstream-with-niubash.sh`, with `BASH_UPSTREAM_DIR` set to that tree and `NIU_BASH_UPSTREAM_SHELL_BIN` set to each binary. The full runs split the sorted `tests/run-*` list (excluding `run-all`, `run-minimal` and `run-gprof`) into parallel groups of 29, 29 and 28 with separate `NIU_BASH_UPSTREAM_OUT_DIR` paths. I counted each harness's `results.tsv` rows.

### Niubash workspace and API checks

Both full runs exited 101. I compared the per-target failure lists with [C45’s suite.py](https://github.com/unixwin/niubash/blob/11f60514ddb55f78498c277673b91470d91b2873/cloud-reports/c45-niu-clusters-de/suite.py). The [same 25 tests](c107-recover-c46/workspace.txt) failed on both builds across 12 targets, including the restricted interactive startup test in `issue359_startup_pty`. The separate `startup_files` target passed all 29 tests on both builds.

| Workspace run | Passed | Failed | Ignored | Failures unique to this run |
| --- | ---: | ---: | ---: | ---: |
| Baseline | 1,985 | 25 | 28 | 0 |
| Both patches | 1,985 | 25 | 28 | 0 |

I used `cargo test --workspace --locked --offline --no-fail-fast` with `CARGO_PROFILE_TEST_DEBUG=0` and `CARGO_BIN_EXE_rubash` pointing at the same baseline debug Rubash executable for both runs. The Niubash builds linked their respective local Rubash libraries. The ignored Windows host and compatibility checks remain unverified.

Both builds passed `cargo fmt --check -p niubash` and `sh scripts/check-rename-clean.sh`. The changed Rubash files passed `rustfmt --edition 2021 --config skip_children=true --check`. The two modified API ledgers were byte-identical. Rubash’s `scripts/check-api-ledger.py --niu` reported all 353 symbols present and all 89 consumed Niubash paths recorded, with warnings for unused entries. The patches applied cleanly in checks against the base pair.

### Checking the archived evidence

The [compressed C86 captures](c107-recover-c46/replay/) preserve each individual run for all four builds. Run these commands from the successor checkout to verify the focused results, the uncompressed replay hashes, and the changed-case file without rebuilding either shell.

```sh
d=cloud-reports/c107-recover-c46
changes=$(mktemp)
python3 "$d/audit.py" --c86 "$d/replay" > "$changes" && cmp "$changes" "$d/c86-changes.jsonl"
```

### Reproducing the comparisons

Run from the successor checkout on Linux with Python 3.12, a clean sibling Rubash containing the commit above, its Bash submodule initialized at `9c465866`, and the locked dependencies cached. The [SHA-256 manifest](c107-recover-c46/SHA256SUMS) identifies the binaries and full replay files used here. Debug paths and build settings can change binary hashes. The verdicts use output bytes and statuses.

```sh
set -eu
d="$PWD/cloud-reports/c107-recover-c46"
out=$(mktemp -d)
mkdir "$out/bash53" "$out/replay" "$out/focused"
git -C ../rubash/third_party/bash archive 9c465866b7d849378369ef700cbe2965aa9691e3 |
  tar xf - -C "$out/bash53"
(cd "$out/bash53" && ./configure --without-bash-malloc && make -j4)
ref="$out/bash53/bash"
"$ref" --version
git fetch --no-tags origin refs/heads/codex/c86-fuzz-700000
for build in before level-only reader-only after; do
  dest="$out/$build"
  mkdir "$dest"
  git worktree add --detach "$dest/niubash" 9432a81c366baecc0e9d732aca37cac77cfb7b69
  git -C ../rubash worktree add --detach "$dest/rubash" 305f14c0d43e6380fdd6825da6b3515f0367f0a2
  case "$build" in
    level-only|after) git -C "$dest/rubash" apply "$d/level.patch" ;;
  esac
  case "$build" in
    reader-only|after)
      git -C "$dest/rubash" apply "$d/reader-rubash.patch"
      git -C "$dest/niubash" apply "$d/reader-niubash.patch" ;;
  esac
  (cd "$dest/niubash" && cargo build --locked --offline --bin niu)
  cp "$dest/niubash/target/debug/niu" "$dest/niu"
  rc=0
  python3 "$d/probes.py" "$ref" "$dest/niu" > "$out/focused/$build.jsonl" || rc=$?
  case "$build" in
    after) test "$rc" = 0 ;;
    *) test "$rc" = 1 ;;
  esac
  python3 "$d/replay_c86.py" "$ref" "$dest/niu" > "$out/replay/$build.jsonl"
done
for build in before after; do
  rc=0
  python3 "$d/probes.py" "$ref" "$out/$build/niu" --edges > "$out/focused/$build-edges.jsonl" || rc=$?
  test "$rc" = 1
done
python3 "$d/audit.py" --focused "$out/focused" --c86 "$out/replay" > "$out/changes.jsonl"
cmp "$out/changes.jsonl" "$d/c86-changes.jsonl"
```

For a quick offline audit of the committed focused results run `python3 cloud-reports/c107-recover-c46/audit.py`. An exit code of 1 from `probes.py` indicates at least one differing tuple. The audit checks the inputs, reference, per-case verdicts and isolation of the two changes.
