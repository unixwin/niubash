# C44 · Script startup in niubash

**System comparison — GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) · UNCALIBRATED**

**All 15 probes diverged on main and matched on the prototype**, including stdout, stderr and exit status. The bare path opened the file too early and installed the arguments too late. The option-led path exposed the wrong name to startup. The prototype routes both forms through the same sequence.

| File invocation | Matches on main | Matches on `d25e083c` |
| --- | ---: | ---: |
| B · bare | 0/8 | 8/8 |
| C · option-led | 0/7 | 7/7 |

## Reproduce

The reference above is identified by the first line of `/usr/bin/bash --version` on this Linux host. It applies to all differential results below. This is a local comparison only, outside the calibrated WSL baseline. The separate vendored C citations describe the intended ordering.

- niubash main was `9432a81c366baecc0e9d732aca37cac77cfb7b69`. The first branch commit, `d808406d`, adds the runner and baseline transcript only.
- Both builds used the checkout selected by the root Cargo path override, sibling rubash `305f14c0d43e6380fdd6825da6b3515f0367f0a2`. The release pin in `scripts/release/rubash-pin.json` differs from the checkout. Both binaries reported Niubash 1.5.10 and rubash `305f14c0d43e`. Neither rubash nor the lockfile changed.
- The build used Cargo 1.101.0, rustc 1.101.0 and the locked dependencies from the local cache. Run from the niubash root with the sibling checkout present. The runner needs Python 3 on Linux.

```sh
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_NET_OFFLINE=true
cargo build --locked
python3 cloud-reports/c44-niu-clusters-bc/run.py target/debug/niu
```

To repeat the baseline without changing the current checkout, place a detached worktree next to it so Cargo finds the same sibling rubash. The final command below is expected to exit 1 on main.

```sh
git worktree add --detach ../niubash-c44-main 9432a81c366baecc0e9d732aca37cac77cfb7b69
(cd ../niubash-c44-main && cargo build --locked)
python3 cloud-reports/c44-niu-clusters-bc/run.py ../niubash-c44-main/target/debug/niu
```

Each transcript lists both triples for every case, including empty byte strings and final newlines.

[run.py](c44-niu-clusters-bc/run.py) starts a new process in a fresh empty directory for **each shell and case**, with stdin from `/dev/null`, an isolated HOME, `LC_ALL=C` and `PATH=/usr/bin:/bin`. It passes `argv[0]="niu"` to both executables so open errors name the same caller. It compares stdout and stderr as separate byte strings and the process return code as an integer. No shell wrapper, decoding, path rewriting, trimming or diagnostic filtering intervenes.

The runner sets `BASH_ENV` to [startup.sh](c44-niu-clusters-bc/startup.sh) and leaves `NIU_ENV` unset. That file prints `start <$0> $# <$1> <$2>` with unset arguments rendered empty, then runs `set -- y`. [body.sh](c44-niu-clusters-bc/body.sh) prints the same fields with `body`. B6 instead creates the previously absent file in startup. B7 exits from startup. B8 and C7 inherit `BASH_ARGV0=custom` and assign `BASH_ARGV0=overridden` during startup to check precedence at both boundaries.

## Probe evidence

**GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) · UNCALIBRATED**

[Main transcript](c44-niu-clusters-bc/before.txt) · [Prototype transcript](c44-niu-clusters-bc/after.txt)

| ID | Words after the shell name | What differed on main |
| --- | --- | --- |
| B1 | `f x` | Startup saw zero arguments. The body saw `x` instead of `y`. |
| B2 | `f` | Even an empty original list erased `y` in the body. |
| B3 | `./f x 'z z'` | Startup missed both arguments. The body got both back. |
| B4 | `missing x` | Missing startup line. Both emitted the same ENOENT diagnostic and returned 127. |
| B5 | `./missing` | Same missing marker with an explicit relative path and no arguments. |
| B6 | `f x`, create | No startup or body, ENOENT and 127. Reference printed both lines with empty stderr and returned 0. |
| B7 | `missing x`, exit | No startup line, ENOENT and 127. Reference printed the marker with empty stderr and returned 23. |
| B8 | `f x`, rename | Same argument loss as B1 even with an inherited name. |
| C1 | `-- f x` | Startup printed `<niu> 1 <x>` in place of `<f> 1 <x>`. |
| C2 | `-u f x` | Same name error with nounset. |
| C3 | `-e ./f x` | Startup printed `niu` in place of `./f`. |
| C4 | `-u -- f x 'z z'` | Wrong name with the correct count and both arguments intact. |
| C5 | `-- -file x` | Startup printed `niu` in place of `-file`. |
| C6 | `-u missing x` | Startup ran with `niu` in place of `missing`. Both returned 127 with identical stderr. |
| C7 | `-o nounset f x`, rename | Startup printed the inherited `custom` in place of `f`. |

Only B6 and B7 differed on stderr or status. All other differences were confined to stdout. For example, the missing operand in B4 produced exactly `b'niu: missing: No such file or directory\n'` on both sides. The missing stdout marker isolated the premature open. B6 and B7 make the ordering observable independently of the wording of that diagnostic.

## Root cause

The following niubash line numbers refer to [main at 9432a81c](https://github.com/unixwin/niubash/blob/9432a81c366baecc0e9d732aca37cac77cfb7b69/src/main.rs#L396).

- **B — the bare path bypassed invocation setup.** In `src/main.rs:396 run`, after launcher dispatch, lines 500–517 constructed a command shell and called `read_script_operand` at 503. Its missing-file arm at 565–571 printed the error and exited the process, making startup unreachable. Even a successful read captured the script too early. The host set the name at 504 and sourced startup at 509, then called `Session::set_positional(args[2..])` at 512. That last call replaced the entire list, including an intentional `set -- y`. The setter in rubash `src/api/session/mod.rs:1258` implements replacement as requested.
- **C — the option path applied the arguments but withheld the name.** `src/main.rs:445–446` dispatched to `run_shell_invocation` at 903. Lines 992–1015 seeded an inherited name, if any, and applied the parsed invocation. Both startup branches at 1094–1113 preceded the first script-specific `set_script_name` at 1114. The open at 1121 was already late enough. This explains why C1 and C2 had the correct `$#` and why the body was correct.
- **The host owns the missing step.** In rubash `src/invocation/mod.rs:74 ShellInvocation::parse`, lines 334–351 and 388–395 keep the file operand separate from the positional tail. niubash `crates/niubash-runtime/src/shell.rs:2207 Shell::apply_invocation_before_startup` delegates through rubash `src/api/session/mod.rs:1183 Session::apply_invocation_before_startup`. In `src/invocation/mod.rs:414 ShellInvocation::apply_to_executor_before_startup`, lines 503–516 handle the explicit `-c` name and 562–588 install positionals. The script name is a separate host responsibility. The standalone rubash CLI's `src/main_startup/mod.rs:170 run_script_file_with_init` is outside this call path.

## Prototype

The ordering follows rubash's vendored `third_party/bash/shell.c`. In `main` at 690–704, `bind_args` (1488–1522) installs the positional tail. At 715–727 GNU temporarily exposes the script name around `run_startup_files` (1147, with the `BASH_ENV` branch at 1214–1220). It restores the caller name for open errors. Only at 778–779 does it call `open_shell_script` (1572–1614), which binds the script name again after successful open.

1. In [src/main.rs](../src/main.rs) at line 502, `run` keeps launcher commands and shell faces intact and forwards a bare file and its arguments to `run_shell_invocation`. The parser stops at the first operand and keeps all later words as data. Both routes now share the existing argument binding and startup exit handling.
2. At lines 975–983, `run_shell_invocation` chooses the script operand ahead of inherited `BASH_ARGV0` when preparing startup. The runtime's `Shell::set_script_name` (`shell.rs:1158`) sets both the reader name and `BASH_ARGV0`. The existing interactive rc and noninteractive profile/env selection stay in place (`Shell::source_non_interactive_env` at 3040). An early exit still goes through `finish_startup_exit`.
3. On return at lines 1091–1092, `read_script_operand` performs lookup and the existing file checks. Its `invocation_argv0` helper already supplies the caller's name for open errors independently of the session's visible name. After a successful read the host reasserts only the script name. No positional write follows startup. This preserves `set --` even when startup changes `BASH_ARGV0`.

## Regression checks

[tests/b5_argv0_routes.rs](../tests/b5_argv0_routes.rs) adds two process tests. One exercises `f x`, `-- f x` and `-u f x` with both an inherited name and an assignment during startup. It checks the name and arguments on both sides of startup. The other exits 23 from startup with a missing operand and checks that stderr stays empty. Both tests failed against the saved main binary and passed against the prototype.

### niubash workspace on Linux

The same command ran on the unchanged main sources and on the branch, with the build environment above and the repository's `RUST_TEST_THREADS=1` setting. The timeout bounds each full suite. No test filters or ignore overrides were applied.

```sh
timeout 30m cargo test --workspace --locked --no-fail-fast
```

| Build | Total | Passed | Failed | Ignored | Failing targets |
| --- | ---: | ---: | ---: | ---: | ---: |
| Main `9432a81c` | 2,038 | 1,981 | 29 | 28 | 13 |
| Prototype `d25e083c` | 2,040 | 1,984 | 28 | 28 | 13 |

**No new failures. Every branch failure also occurred on main.** Both runs returned 101. I summed the [per-target libtest results](c44-niu-clusters-bc/targets.tsv) across 182 targets and checked them against individual results. I compared [every failure by target and full test name](c44-niu-clusters-bc/failures.tsv), including the failures printed on separate lines after test diagnostics. Both new regression tests passed. No existing test was removed. All 29 tests in `tests/startup_files.rs` passed on both builds, and all nine tests in `tests/b5_argv0_routes.rs` passed on the branch.

The sole main-only failure was `shell::tests::issue947_rc_export_selects_the_segments_floor_prompt`. The background-job prompt assertion at `crates/niubash-runtime/src/shell_tests.rs:4412` failed in the main run. Both suites used the same runtime unit-test executable. Five isolated reruns of that executable with `--exact` all passed. I count the original full-suite outcomes and do not attribute this difference to the startup fix.

`cargo fmt --check -p niubash` and `sh scripts/check-rename-clean.sh` passed. This run covers Linux default tests. Windows-specific and explicitly ignored tests were outside the run.

### Separate upstream fixture gate

This gate compares niu with checked-in expected output. It is independent of the system-shell differential and the Cargo totals.

| Build | Runners | Passed | Failed |
| --- | ---: | ---: | ---: |
| Main | 86 | 62 | 24 |
| Prototype | 86 | 62 | 24 |

The [runner names, verdicts and exit codes](c44-niu-clusters-bc/upstream.tsv) were identical (`cut -f1-3` on each `results.tsv`, then `diff -u` returned 0). `run-invocation` passed on both. The upstream gate remains red. The harness itself returned 0 even with failing rows, so the counts use the rows.

The untouched fixture lacked compiled helpers. An initial main run reported 47 failures, including missing-command diagnostics. For the paired runs I copied the vendored tests to a scratch directory and built the GNU helper programs from the same tree. I used the saved main binary and an isolated build of the same prototype sources as `d25e083c`. The original checkout and expected files were left intact.

```sh
fixture=$(mktemp -d)
cp -R ../rubash/third_party/bash/tests "$fixture/"
for h in recho zecho printenv xcase; do
  cc -O2 -o "$fixture/tests/$h" "../rubash/third_party/bash/support/$h.c"
done
# Repeat with each saved binary and a distinct output directory under target.
BASH_UPSTREAM_DIR="$fixture" \
  NIU_BASH_UPSTREAM_SHELL_BIN="$binary" \
  NIU_BASH_UPSTREAM_OUT_DIR="$PWD/target/c44-gate-$label" \
  timeout 20m /usr/bin/bash scripts/run-bash-upstream-with-niubash.sh
```
