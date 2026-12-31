# Independent verification of Niubash [PR #1485](https://github.com/unixwin/niubash/pull/1485)

## What changed since the issue was filed

[Issue #1452](https://github.com/unixwin/niubash/issues/1452) described a missing explanation for two counts. Current main already has one. [#1463](https://github.com/unixwin/niubash/pull/1463) and [#1464](https://github.com/unixwin/niubash/pull/1464) landed as `bc6200a2` and `d5318734`. Main’s `docs/planning/bash-upstream-local.md` explains the arithmetic at line 20 and distinguishes the historical ledger at line 88. Neither README points readers there, and a search of tracked Markdown finds none of the three renamed runners. The PR fills those gaps. Its patch passes `git apply --check` on current main. Adding the section as written would leave overlapping explanations, so I recommend keeping one reconciliation with the complete table and both README links.

I read the GitHub description and full diff, fetched `git fetch origin pull/1485/head`, and checked the local three-dot diff against the same head. I used current `origin/main` for the before/after probes and the actual common ancestor for attribution. `git rev-list --left-right --count` returned 118 commits unique to main and 1 unique to the PR.

| Snapshot | Niubash commit | Rubash from `scripts/release/rubash-pin.json` | Main Rust files | Physical lines | Net lines |
| --- | --- | --- | ---: | ---: | ---: |
| Current main | `9432a81c366baecc0e9d732aca37cac77cfb7b69` | 1.5.10 · `ae6bab4bb7b390ee767cba1c9457f844d78c3b97` | 159 | 76,259 | 52,756 |
| PR merge base | `7e8e7b293a566866696be686c987403d89f90495` | same as PR head | 129 | 75,502 | 52,162 |
| PR head | `a0261e60225d82568a674a80c7e8a324d851dcd3` | 1.5.9 · `83db5d8587549a0a6efec1c15e0ab5c5b300298b` | 129 | 75,502 | 52,162 |

I ran `python3 scripts/count_code_size.py --json` in each checkout and read `main_bucket`. The PR’s net delta is zero. `git diff --check` passed. The PR adds 32 lines and removes 4 across `README.md`, `README-zh.md`, `docs/planning/bash-upstream-local.md` and `docs/src/rubash-bash-compat-matrix.md`. The non-Markdown diff is empty. No code moved or split, so a moved-line multiset comparison does not apply.

## Independent counts and documentation probes

Both Rubash pins select Bash mirror [`9c465866`](https://github.com/caomengxuan666/bash-source-mirror/tree/9c465866b7d849378369ef700cbe2965aa9691e3/tests). I also resolved the historical ledger’s Rubash commit `764b9dde`. Its Bash gitlink is different (`b460816602167718f78a6233164e8875f49b75b2`), but both `tests` tree IDs are `d28713726d30f6cac47da063b38df329438d2f78`. A diff scoped to `tests/` returned zero files. This directly checks that the fixture used to explain the historical denominator is relevant.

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
| Table entries with correct input and explicit net change | 0 of 4 rows have a delta column | 8 of 8 |
| English and Chinese README source bullets at line 71 | Both give 83/83, neither links the gate | Both add 86 and link the unique heading at line 117 |
| Compatibility matrix upstream row at line 14 | Only 83/83 | Separates the 83-file ledger and 86/86 binary gate |
| Explanation of focused vs full invocations | Focused example, unqualified target | Explicit scope, unchanged 86 total / 86 passed / 0 failed target |

The fragment `#why-the-readme-says-8383` matches the heading after lowercasing, removing the slash and replacing spaces with hyphens. The relative harness path resolves, and the external links name the verified Rubash script and fixture commits. Both scripts compare different things. Rubash’s [baseline](https://github.com/unixwin/rubash/blob/83db5d8587549a0a6efec1c15e0ab5c5b300298b/scripts/true-baseline.sh#L367-L377) saves stderr and exit status separately and diffs stdout. Niubash checks the upstream runner’s exit status and filtered log. I verified the historical suite membership and counting method. I did not rerun the historical Windows ledger or independently certify its pass classifications.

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
