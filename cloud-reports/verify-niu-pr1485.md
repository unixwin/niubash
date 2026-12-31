# Independent verification of Niubash [PR #1485](https://github.com/unixwin/niubash/pull/1485)

**PASS for the documentation.** The 83 Rubash files map exactly to 86 Niubash runners. All eight exceptional rows, the two README links and the compatibility matrix agree with the checked sources. Every runner whose verdict differed from current main gave the same result on the PR’s own base and head.

**Neither Linux binary passed the 86/86 gate.** Main passed 64 runners and failed 22. The PR head passed 58 and failed 28. The PR describes the required threshold and keeps it separate from the historical engine result.

## What changed since the issue was filed

[Issue #1452](https://github.com/unixwin/niubash/issues/1452) described a missing explanation for two counts. Current main already has one. [#1463](https://github.com/unixwin/niubash/pull/1463) and [#1464](https://github.com/unixwin/niubash/pull/1464) landed as `bc6200a2` and `d5318734`. Main’s `docs/planning/bash-upstream-local.md` explains the arithmetic at line 20 and distinguishes the historical ledger at line 88. Neither README points readers there, and a search of tracked Markdown finds none of the three renamed runners. The PR fills those gaps. Its patch passes `git apply --check` on current main. Adding the section as written would leave overlapping explanations, so I recommend keeping one reconciliation with the complete table and both README links.

I read the GitHub description and full diff, ran `git fetch origin pull/1485/head` and confirmed the local three-dot diff matched GitHub’s patch. I used current `origin/main` for the before/after probes and the actual common ancestor for attribution. `git rev-list --left-right --count` returned 118 commits unique to main and 1 unique to the PR.

| Snapshot | Niubash commit | Rubash from `scripts/release/rubash-pin.json` | Main Rust files | Physical lines | Net lines |
| --- | --- | --- | ---: | ---: | ---: |
| Current main | `9432a81c366baecc0e9d732aca37cac77cfb7b69` | 1.5.10 · `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` | 159 | 76,259 | 52,756 |
| PR merge base | `7e8e7b293a566866696be686c987403d89f90495` | same as PR head | 129 | 75,502 | 52,162 |
| PR head | `a0261e60225d82568a674a80c7e8a324d851dcd3` | 1.5.9 · `83db5d8587549a0a6efec1c15e0ab5c5b300298b` | 129 | 75,502 | 52,162 |

I ran `python3 scripts/count_code_size.py --json` in each checkout and read `main_bucket`. The PR’s net delta is zero. `git diff --check` passed. The PR adds 32 lines and removes 4 across `README.md`, `README-zh.md`, `docs/planning/bash-upstream-local.md` and `docs/src/rubash-bash-compat-matrix.md`. The non-Markdown diff is empty. No code moved or split, so a moved-line multiset comparison does not apply.

## Independent counts and documentation probes

Both Rubash pins select Bash mirror [`9c465866`](https://github.com/caomengxuan666/bash-source-mirror/tree/9c465866b7d849378369ef700cbe2965aa9691e3/tests). I also resolved the historical ledger’s Rubash commit `764b9dde`. Its Bash gitlink is different (`b460816602167718f78a6233164e8875f49b75b2`), but both `tests` tree IDs are `d28713726d30f6cac47da063b38df329438d2f78`. A diff scoped to `tests/` returned zero files. The same file inventory therefore applies to both snapshots.

[The inventory probe](verify-niu-pr1485/inventory.py) enumerates regular files independently, executes just the two reviewed list selectors and checks their exact name lists. It parses the `${THIS_SH}` invocations, resolves `TEST_NAME` for `dbg-support`, `dbg-support2` and `set-x`, and handles input redirection. It then checks the PR table against those results.

| Probe | Current main | PR head |
| --- | --- | --- |
| Rubash `scripts/true-baseline.sh` line 158 vs top-level `*.tests` | 83, exact list | 83, exact list |
| Rubash README clean-name list plus separately discussed `nameref` | 82 + 1, same set | 82 + 1, same set |
| Niubash `scripts/run-bash-upstream-with-niubash.sh` lines 181–191 vs top-level regular `run-*` | 88 found, 86 selected | 88 found, 86 selected |
| Actual default exclusions | `run-all` and `run-minimal` present, `run-gprof` absent | Same |
| Runner stem equals suite stem and script invokes that file | 78 | 78 |
| Nonmatching stems | 5 suites, 8 runners | 5 suites, 8 runners |
| Top-level inputs passed to `THIS_SH` | 87 distinct, all 83 suites once | 87 distinct, all 83 suites once |
| Exceptional runners named anywhere in the planning page | 5 of 8 | 8 of 8 |
| Table entries with correct input and explicit net change | 4 rows, no delta column | 8 of 8 |
| English and Chinese README source bullets at line 71 | Both give 83/83, neither links the gate | Both add 86 and link the unique heading at line 117 |
| Compatibility matrix upstream row at line 14 | Only 83/83 | Separates the 83-file ledger and 86/86 binary gate |
| Explanation of focused vs full invocations | Focused example, unqualified target | Explicit scope, unchanged 86 total / 86 passed / 0 failed target |

The fragment `#why-the-readme-says-8383` matches the heading after lowercasing, removing the slash and replacing spaces with hyphens. The relative harness path resolves, and the external links name the verified Rubash script and fixture commits. Rubash’s [baseline](https://github.com/unixwin/rubash/blob/83db5d8587549a0a6efec1c15e0ab5c5b300298b/scripts/true-baseline.sh#L367-L377) saves stderr and exit status separately and diffs stdout. Niubash checks the upstream runner’s exit status and filtered log. I verified the historical suite membership and counting method. I did not rerun the historical Windows ledger or independently certify its pass classifications.

### Every exception, traced to the runner

| Runner and source line | Input observed on both revisions | Effect on count |
| --- | --- | ---: |
| `run-glob-test` L6 | `glob.tests` | 0 |
| `run-exp-tests` L1 | `exp.tests` | 0 |
| `run-histexpand` L3 | `histexp.tests` | 0 |
| `run-dirstack` L1, L4 | `dstack.tests` and `dstack2.tests` | −1 |
| `run-array2` L3 | `array-at-star` | +1 |
| `run-dollars` L1 | `dollar-at-star` | +1 |
| `run-execscript` L25 | `execscript` | +1 |
| `run-input-test` L1 | `input-line.sh` on stdin | +1 |

There are 78 + 3 + 2 = 83 suite files and 78 + 3 + 1 + 4 = 86 runners. The four extra inputs explain why subtracting one for the shared runner yields a net increase of three. The exclusion list has three names, but subtracting three from the 88 files on disk would undercount by one.

## Builds and tests

I used separate detached Niubash and Rubash worktrees on Linux x86_64, Rust and Cargo 1.101.0, and Python 3.12.14. Both `cargo build --locked` runs started with empty targets and succeeded. The main binary identified itself as Niubash 1.5.10 with Rubash `ae6bab4bb7b3`. The head binary reported Niubash 1.5.9 with Rubash `83db5d858754`. I reran the inventory after each build and `cmp` found no changes. The system interpreter was **GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu), UNCALIBRATED**. It drove the harness. The runner expectations came from the pinned fixture, and the direct byte probes used literal expectations.

**The PR touches no test files.** The applicable count on each revision is 0 passed and 0 failed. I ran the following additional integration targets with `--include-ignored` and `--no-fail-fast`. Their per-test names and verdicts matched exactly.

| Additional target | Main pass / fail | Head pass / fail |
| --- | ---: | ---: |
| `tests/issue993_git_bash_dropin.rs`, including both README checks | 10 / 0 | 10 / 0 |
| `tests/issue384_platform_support_docs_regressions.rs` | 2 / 0 | 2 / 0 |
| `tests/host_contract.rs` | 52 / 0 | 52 / 0 |
| `tests/compat.rs` | 17 / 1 | 17 / 1 |
| **Total** | **81 / 1** | **81 / 1** |

Both Cargo test commands failed only on `compat::bash_smoke`. Line 84 of `tests/compat/fixtures/bash_smoke.sh` runs `cmd.exe /C echo child:%MYVAR%`. Both runs reported `niu: line 84: cmd.exe: command not found` and lacked `child:123` in stdout. The Linux host had no `cmd.exe`. The host-contract numbers are libtest’s counts, including 31 functions with an immediate non-Windows return. These results do not certify the Windows toolchain.

### Full local gate

I ran the unmodified harness without runner arguments, supplied each checkout’s own `target/debug/niu` through `NIU_BASH_UPSTREAM_SHELL_BIN`, and read the rows in `results.tsv`. The default list matched the independent enumeration on both revisions. Each script ran even when an earlier one failed. The configured runs below are the final results. The before/after SHA-256 checks on both executables passed.

| Run | Main pass / fail | PR head pass / fail |
| --- | ---: | ---: |
| **Configured fixture, fixed binaries** | **64 / 22** | **58 / 28** |
| Preliminary, only the four test helpers built | 61 / 25 | 56 / 30 |

**Attribution.** Both configured runs passed 57 of the same runners and failed 21 of the same runners. The remaining eight verdicts differed. I built the merge base with `cargo build --locked` using the same pinned Rubash as the PR head, reusing cached dependencies. I reran those eight runners and `run-array` on that build. All nine matched the PR head in status, runner exit code and exact bytes of the filtered log. The PR head reproduced the base behavior in every differing case.

| Focused merge-base control | Current main | PR base | PR head |
| --- | --- | --- | --- |
| `run-arith`, `run-complete`, `run-dollars`, `run-exp-tests`, `run-invocation`, `run-nquote4`, `run-quotearray` | PASS | FAIL | FAIL |
| `run-varenv` | FAIL | PASS | PASS |
| `run-array` | FAIL | FAIL | FAIL |

Matching statuses alone can hide different output. Both revisions differ from the fixture in the spacing in the `array2.sub` syntax diagnostic at `array.right` line 142. The PR head also produced other array differences, which the base reproduced. Across the configured runs the filtered logs were empty on both sides for 57 runners, identical and nonempty for 14, and different for 15. The [full table](verify-niu-pr1485/runners.tsv) identifies every runner.

**Why the first runs differed.** I built `recho`, `zecho`, `printenv` and `xcase` from the mirror’s `support/` sources. The initial external checkout lacked `examples/loadables/Makefile`, `config.h` and `version.h`. In another clone of the same commit I ran `./configure` and `make -o configure version.h`, using the shipped configure script because Autoconf was unavailable. The tracked tests were unchanged. `run-glob-bracket` and `run-heredoc` then passed on both revisions, first in isolation and again in the full gate.

The preliminary run also overlapped Cargo relinking the debug binary for integration tests. Main’s `run-jobs` logged an abort in that interval. I restored the original builds with `cargo build --locked`, checked the hashes against the saved binaries and reran the affected main group. `run-jobs` passed there and in both configured gates. Those three runners account for all changes between preliminary and configured verdicts. Remaining failures include missing `/dev/tty` access in `run-read` and `run-test`, locale warnings in `run-glob-test` and output mismatches. The counts are local observations and do not establish a root cause for every failure.

## Focused selection and neighboring behavior

[The gate probes](verify-niu-pr1485/gate.py) captured stdout, stderr and process exit code without stripping, newline conversion or shell substitution. [Main](verify-niu-pr1485/main.json) and [head](verify-niu-pr1485/head.json) contain the process transcripts. To recover the original bytes, parse the JSON and encode each stream as `latin-1`. The focused and synthetic transcripts differ only in the output directory. The path-rejection and direct shell probes gave identical bytes and exit codes.

| Probe | Observation on both builds |
| --- | --- |
| Focused real invocation with `run-case run-alias run-case` | Three passes in that order. Repetition counts twice and default discovery does not append more runners. |
| Reject path separators | Both `./run-alias` and `.\run-alias` exit 2, emit no stdout and create no result rows. Stderr is `Refusing runner name with path separators: ` followed by the operand and LF. |
| Nested files | Both selectors skip `misc/dev-tcp.tests`, `misc/read-nchars.tests`, `misc/wait-bg.tests` and `misc/run-r2.sh`. |
| Synthetic default discovery | A separate fixture supplies all three excluded names and `nested/run-hidden`. None ran. Of the other three, a warning and blank line passed, ordinary output with exit 0 failed, and a silent exit 7 failed. |
| Explicitly name synthetic `run-gprof` | One result, FAIL with runner exit 19. Default exclusions do not constrain explicit names. |
| Harness status | Both synthetic runs exited 0 even with failed rows. Lines 364–375 of the harness require runner status 0 and an empty filtered log. Read the counts and TSV to decide whether the gate passed. |

Direct `niu -c` controls used literal expected bytes. The table uses Python bytes notation. All three checks passed on both builds.

| Control | stdin | stdout | stderr | Exit |
| --- | --- | --- | --- | ---: |
| Quoted positional expansion including an empty word | `b''` | `b'<a b>\n<>\n<c>\n'` | `b''` | 0 |
| `IFS= read -r` and print without a newline | `b' a\\b \n'` | `b' a\\b '` | `b''` | 0 |
| NUL output, stderr and explicit nonzero exit | `b''` | `b'A\x00B'` | `b'err\n'` | 7 |

## Reproduce and inspect

Run `bash cloud-reports/verify-niu-pr1485/replay.sh` from the verification branch with a sibling Rubash checkout containing the pinned commits and the initialized Bash mirror. The [replay script](verify-niu-pr1485/replay.sh) uses Git, Python, Cargo, GCC, Make and GNU command-line tools. It creates fresh scratch worktrees and prints their location. It runs Cargo tests after the gates to keep the executable fixed. The extra tests’ nonzero status is printed so both revisions can finish. The [collector](verify-niu-pr1485/collect.py) joins the results by runner name and compares the filtered logs byte for byte.

- [Main inventory, binary hash and test summaries](verify-niu-pr1485/main.txt) and [head inventory, binary hash and test summaries](verify-niu-pr1485/head.txt)
- [All runner inputs, statuses, exit codes and log comparisons](verify-niu-pr1485/runners.tsv). `main` and `head` are the configured full runs. `prelim_*` preserve the initial verdicts. A dash in a base column means that runner was outside the focused control.
- [Main process transcripts](verify-niu-pr1485/main.json), [head process transcripts](verify-niu-pr1485/head.json) and [merge-base controls](verify-niu-pr1485/base.json). `default` is the configured full run. `preliminary` is the first run. Output paths are preserved as printed.
