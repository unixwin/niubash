# C58 · Niubash themes and prompt segments

**175 fresh cases · 148 MATCH · 27 DIVERGENCE · all comparisons UNCALIBRATED**

[Case index with verdicts and links](c58-niu-theme-battery/index.md) · [Original recordings](c58-niu-theme-battery/runs/) · [Reduced recordings](c58-niu-theme-battery/reduced/) · [Build and binary hashes](c58-niu-theme-battery/runs/versions.json)

The live loader switched themes, honored rc overrides and restored the built-in prompt after a claim was released. The clearest functional difference was in **theme preview**. A single prompt substitution ran twice. This doubled calls to a delayed Git helper, repeated error output and could make the preview show a different value from the first live prompt.

The other differences involved control bytes under `NO_COLOR` and `TERM=dumb`, a newline and the initial command number. Several failing cases isolate the same behavior. A second full run reproduced every verdict and set of differing fields. Each divergent input also has a separately executed reduction. Neither replays nor reductions count toward the total.

## Coverage

The references below apply to every result in their row. The [index](c58-niu-theme-battery/index.md) repeats the versioned label per case. Each record includes the exact reference, tested input, observations, comparison target and fields that differed.

| IDs | What ran | MATCH | DIVERGENCE | UNCALIBRATED reference |
|---|---|---:|---:|---|
| B01–B24 | Noninteractive source, startup, `@P`, exit and tool errors | 24 | 0 | GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| P01–P09, P14–P16 | Preview gate, hooks, markers, color and exit | 12 | 0 | Niubash 1.5.10 @ 9432a81c, preview documentation |
| P10–P13, P17–P19 | Preview with substitutions | 2 | 5 | GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) plus Niubash 1.5.10 @ 9432a81c, preview envelope |
| S01–S19 | Live theme changes, variables, escapes, hooks | 17 | 2 | GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| E01–E13 | Broken segments, hook errors and recovery | 13 | 0 | GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| G01–G18 | External themes with real, absent, slow or failing Git | 18 | 0 | GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| F01–F36 | Native presets, invalid elements, claims, release and overrides | 36 | 0 | Niubash 1.5.10 @ 9432a81c, configuration and prompt contracts |
| L01–L19 | Install, enable, replace, sync, disable and load themes | 19 | 0 | Niubash 1.5.10 @ 9432a81c, plugin and prompt contracts |
| N01–N07 | Native `git` and `vcs` on Linux | 7 | 0 | Niubash 1.5.10 @ 9432a81c, non-Windows renderer |
| C01–C12 | `NO_COLOR=1`, including plain claims and dumb terminals | 0 | 12 | Niubash 1.5.10 @ 9432a81c, AM05 zero-SGR criterion |
| D01–D08 | `TERM=dumb`, editor controls and prompt payload | 0 | 8 | GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| **Total** | **43 noninteractive, 132 PTY** | **148** | **27** | **UNCALIBRATED** |

## Divergences and minimized reproductions

### Preview evaluates a claimed prompt twice

**UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu) and Niubash 1.5.10 @ 9432a81c.** Niubash ran `-c` with `NIU_PRINT_RENDERED_PS1=1`. The reference ran the same assignment and a single GNU `"${PS1@P}"` expansion inside a matching `printf` envelope. The [preview child contract](../crates/niubash-runtime/src/plugins/theme_preview.rs#L1-L29) describes one interactive pass. These tests exercise that child directly. They do not measure menu caching or the parent’s render deadline.

| Case | Observed difference | Executed minimum |
|---|---|---|
| [P12](c58-niu-theme-battery/runs/P12.json) | Both printed `lagoon> `. The stub logged two full calls in Niubash and one in GNU. The processes took 489.088 and 240.219 ms respectively. | [RP12](c58-niu-theme-battery/reduced/RP12.json) · `PS1='$(git)'` with the fast stub, no arguments |
| [P13](c58-niu-theme-battery/runs/P13.json) | Both rendered `ab`. Niubash called Git twice and emitted `GIT_ERR\n` twice. GNU did each once. | [RP13](c58-niu-theme-battery/reduced/RP13.json) · `PS1='$(git)'` with the failing stub |
| [P17](c58-niu-theme-battery/runs/P17.json) | A helper marked its first call on disk. Preview printed `B` where GNU printed `A`. | [RP17](c58-niu-theme-battery/reduced/RP17.json) · `PS1='$((++i))'` yielded `2` versus `1` |
| [P18](c58-niu-theme-battery/runs/P18.json) | A helper failed on its first call. Preview showed `ready` where GNU showed `retry`. | [RP18](c58-niu-theme-battery/reduced/RP18.json) · `PS1='$(test -f f\|\|echo a;>f)'` yielded an empty payload versus `a` |
| [P19](c58-niu-theme-battery/runs/P19.json) | Two helpers wrote `ABAB` to stderr in Niubash and `AB` in GNU. | [RP19](c58-niu-theme-battery/reduced/RP19.json) · `PS1='$(echo >&2)'` produced two LFs versus one |

The same stateful claim as P17 produced `A` then `B` on successive live prompts in both shells ([S19](c58-niu-theme-battery/runs/S19.json)). A counter in `PROMPT_COMMAND` itself ran once in [P16](c58-niu-theme-battery/runs/P16.json). The implementation is consistent with that distinction. [Preview](../crates/niubash-runtime/src/shell.rs#L3485-L3495) calls the pre-prompt hooks, which [synchronize the prompt](../crates/niubash-runtime/src/shell.rs#L3577-L3578) and [expand PS1](../crates/niubash-runtime/src/shell.rs#L3420), then preview expands PS1 again.

### Color and dumb terminals

**UNCALIBRATED Niubash 1.5.10 @ 9432a81c, [AM05](../docs/audit/adversarial-matrix.md#L235-L262).** AM05 is a project audit target that calls for zero ANSI Select Graphic Rendition (SGR) sequences in `NO_COLOR` sessions. I applied that strict criterion to the idle prompt frames on Linux, including resets. This is a narrower observation window than the full wizard journey in the audit. All C cases used themes without explicit user color escapes. Visible text matched throughout. Across the checked frames the recorder found 121 SGR sequences.

| Cases | Reduction, in addition to `NO_COLOR=1` | First frame in the reduced runs |
|---|---|---|
| C01–C03, C07, C11 | [No rc or selection](c58-niu-theme-battery/reduced/RC01.json) | 14 SGR sequences, including bold/default styling |
| C04–C06, C12 | [`PS1=x`](c58-niu-theme-battery/reduced/RC04.json) | 6 SGR sequences, including `ESC[92m` before `x` |
| C08, C10 | [`TERM=dumb`, no rc](c58-niu-theme-battery/reduced/RC08.json) | 9 SGR sequences |
| C09 | [`TERM=dumb` and `PS1=x`](c58-niu-theme-battery/reduced/RC09.json) | Only `ESC[0m`. This fails the literal rule without showing a color change. |

**UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu).** D01–D08 all reduce to [`TERM=dumb` and `PS1=x`](c58-niu-theme-battery/reduced/RD01.json). The prompt payloads agreed, including explicitly authored escapes in D08. GNU sent no surrounding editor control sequences. The Niubash frame below includes bracketed paste, cursor visibility, a reset, absolute positioning and erase. Neither shell requested a cursor position in these dumb sessions. `ESC` denotes byte `1b`.

```text
Niubash  ESC[?2004h ESC[?25l ESC[0m ESC[?25l ESC[24;1H ESC[24;1H ESC[J x ESC[?25h
GNU      x
```

The spaces between tokens above are separators. The original and reduced JSON strings retain every byte. S17 and S18 separately compared user-authored SGR content inside PS1. Both shells preserved it with empty and nonempty `NO_COLOR`. Those cases check Bash expansion, while the C cases check automatic styling against AM05.

### Two PS1 escape differences

**UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu).** Both differences remain on the first idle frame with just one escape in the rc.

| Case | Minimum | Niubash payload | GNU payload | Scope |
|---|---|---|---|---|
| [S12](c58-niu-theme-battery/runs/S12.json) | [`PS1='\n'`](c58-niu-theme-battery/reduced/RS12.json) | `0d 0a` | `0d 0d 0a` | PTY byte difference. The extra carriage return need not change the visible row. |
| [S14](c58-niu-theme-battery/runs/S14.json) | [`PS1='\#'`](c58-niu-theme-battery/reduced/RS14.json) | `2` | `1` | With two subsequent `:` commands, the original sequences were `2, 2, 3` and `1, 2, 3`. |

## Loading, fallback and slow tools

**UNCALIBRATED Niubash 1.5.10 @ 9432a81c.** The [local manager](c58-niu-theme-battery/driver.py) has the oh-my-bash directory layout and a small purpose-written loader. Each L case used the built binary’s plugin commands in a new home, followed by a fresh interactive process. The recordings retain setup outputs, spec and generated loader. [L03](c58-niu-theme-battery/runs/L03.json) switched from tide to dusk. L04 re-synced the reverse choice. L05–L07 removed or suppressed activation. L08–L09 demonstrated that the user rc ran after the loader. Loading a theme that returned an error before setting PS1 restored the native prompt in L12. An assignment before a failing return survived in L13. A failed substitution between literals left `MIST> ` in L14. These outcomes distinguish loss of the entire claim from loss of one segment.

The [configuration guide](../docs/src/configuration.md#L43-L74), [prompt ownership rules](../docs/src/advanced-usage.md#L322-L345), [plugin guide](../docs/src/plugins.md#L29-L57) and [legacy selector note](../skills/niubash/references/prompt-plugins.md#L9-L22) govern the F and L cases. The five native presets, side selection, overrides and release were exercised live. F28–F33 reported invalid selections and kept the shell usable. In [F32](c58-niu-theme-battery/runs/F32.json) dropping the only unknown left element left a blank left side and the valid right directory. The [parser contract](../crates/niubash-runtime/src/config_resolve.rs#L124-L174) specifies dropping unknown elements. A nonempty PS1 continued to hide a changed native selection until released in F13.

On Linux the [native VCS renderer](../crates/niubash-runtime/src/prompt_segments_content.rs#L283-L289) explicitly yields no segment. All N sessions started in a real local worktree. Neither the real branch nor a fixture branch appeared. Instrumented helpers logged no starts. N06 reached the first idle frame in 50.196 ms with a 2.25 s stub available on PATH. These results do not cover the Windows Git cache, timeout or asynchronous repaint.

**UNCALIBRATED GNU bash 5.2.37(1)-release (x86_64-pc-linux-gnu).** The external PS1 and hook cases do run Git on Linux. G01 read `reef` from a real repository. For the other tool scenarios, PATH contained only an empty directory or a single controlled executable. The stub logged starts, arguments and finishes. G07 preserved partial stdout before the fallback. G11 let the Git error through once and kept both surrounding literals. G14 stopped invoking the slow tool when the prompt changed. E01–E13 cover error propagation, partial text, replacement, hooks and recovery. In E13 a failing substitution left the previous command’s status of 7 intact.

| Case | Tool behavior | Niubash first frame, ms | GNU first frame, ms | Display in both |
|---|---|---:|---:|---|
| [G02](c58-niu-theme-battery/runs/G02.json) | No executable | 42.494 | 22.498 | `[offline]> ` |
| [G03](c58-niu-theme-battery/runs/G03.json) | No added delay | 100.288 | 10.184 | `[shoal]> ` |
| [G04](c58-niu-theme-battery/runs/G04.json) | 230 ms sleep | 288.260 | 239.879 | `[lagoon]> ` |
| [G05](c58-niu-theme-battery/runs/G05.json) | 2.25 s sleep | 2299.246 | 2260.986 | `[deep]> ` |
| [G09](c58-niu-theme-battery/runs/G09.json) | 180 ms sleep, exit 42 | 234.717 | 189.713 | `[offline]> ` |
| [G12](c58-niu-theme-battery/runs/G12.json) | Theme uses `timeout .06` around 230 ms helper | 153.276 | 67.987 | `alateb` |
| [G13](c58-niu-theme-battery/runs/G13.json) | Two 230 ms calls | 512.604 | 480.224 | `lagoon/lagoon> ` |

These single observations run from just before process launch to the last terminal read before the first command. They include startup and scheduling. The driver ran up to three cases concurrently. Timing is descriptive and excluded from verdicts. In G05 both prompts waited for the helper. In G12 the timeout came from the theme, and the log contains a start without a finish.

## Evidence and comparison rules

- Built `target/debug/niu` with `cargo build --locked` at `9432a81c366baecc0e9d732aca37cac77cfb7b69`, the checked `origin/main` tip when the branch was created. The debug build reported Niubash 1.5.10. Its Cargo path override used the clean sibling rubash checkout at `305f14c0d43e6380fdd6825da6b3515f0367f0a2`, which differs from the [release pin](../scripts/release/rubash-pin.json). This is a Linux x86_64 checkout build. No product files changed.
- The only GNU shell used was **UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu)**, `/usr/bin/bash`, including its own interactive editor. There was no separate Readline build or upstream calibration. For proprietary behavior the reference was **UNCALIBRATED Niubash 1.5.10 @ 9432a81c**. Source documentation and preset definitions fill in details omitted by the guide. Filenames in JSON without a top-level directory are relative to `crates/niubash-runtime/src/`.
- [cases.py](c58-niu-theme-battery/cases.py) defines the inputs and documented expectations. The noninteractive runs used 36 command strings, 4 stdin scripts and 3 script files. They compare stdout, stderr and exit status exactly. Instrumented Git call logs are compared where present. There were 89 paired GNU cases, including the 7 preview substitutions with a matching marker envelope.
- The custom [PTY driver](c58-niu-theme-battery/driver.py) used `openpty`, a new session, a controlling terminal and a fresh home per process. It used 24 rows and normally 120 columns, with 40 for the narrow probes. GNU read the same rc using `--noprofile --rcfile`. The driver answered `ESC[6n` with `ESC[1;1R` and waited for a completed prompt plus 35 ms of quiet before sending a command. The fixed cursor reply makes this a byte and content test. It cannot establish physical cursor placement.
- In each primary PTY run, stdin, stdout and stderr shared the slave. `niu.pty` is the unmodified master stream, including repaint, echo and terminal line discipline. The 132 primary Niubash recordings contain 51,483 bytes and 202 idle prompts. The merged stream does not identify which file descriptor emitted each byte. A separate execution with stdout on a second PTY supplies `niu.split.stdout`, `niu.split.stderr` and `niu.split.exit`. These are independent recordings and can differ in paths, clocks or timing. Each execution has its own status. GNU records use the same structure.
- The events are `[milliseconds, direction, byte count or input string]`. Each read advances the indicated stream by its byte count. JSON string fields encode back to the original bytes with UTF-8. No invalid byte sequences required replacement. Cursor replies and input are separate events. For example, `python3 -c 'import json,sys; sys.stdout.buffer.write(json.load(open("runs/G05.json"))["niu"]["pty"].encode())' > G05.bin` extracts one exact stream from the corpus directory.
- [grade.py](c58-niu-theme-battery/grade.py) compares idle frames bounded by recorded input events, excluding the previous command’s echo, banner and editor wrapper. GNU cases compare PS1 bytes including user escapes and carriage returns, pre-prompt diagnostics, status and any Git log. D additionally checks editor control sequences outside the claim. Native cases compare left and right text, status, configured diagnostics, palette probes and any Git log. They remove SGR for text comparison, map CRLF to LF and allow only the declared clock, duration and working-directory fields to vary. C checks all SGR in the complete idle frame separately. A MATCH is scoped to these fields. It does not imply identical editor traffic.
- [reduce.py](c58-niu-theme-battery/reduce.py) re-executes a small witness per original failure and checks the differing fields against the original. The reductions preserve the symptom, including the distinction between reset-only output and styled output. They are hand reductions, without a claim of global byte minimality. Each reduced record has its own UNCALIBRATED reference, verdict and original ID.

## Reproduction

Use the recorded sibling checkout and tool versions for the closest match. These commands start at the repository root. The offline checks read only the committed records. The fresh capture goes into a separate temporary directory.

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo build --locked
cd cloud-reports/c58-niu-theme-battery
python3 -B index.py
out=$(mktemp -d)
python3 -B collect.py "$out/runs"
python3 -B grade.py "$out/runs" --write
python3 -B reduce.py "$out" --capture
python3 -B index.py --repeat "$out/runs"
```

To isolate a case, pass its ID after a new output directory to `collect.py`. For example, `python3 -B collect.py "$out/one" P13` saves a new raw capture. The full-set checks intentionally require every ID.
