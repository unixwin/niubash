# C58 case index

[Report](../c58-niu-theme-battery.md) · [Build and versions](runs/versions.json)

Each ID opens the input, raw bytes, exact reference, expectations and comparison. A minimum opens a fresh replay of the reduced input. For cmd, script and stdin the array contains stdout then stderr. For PTYs it lists idle prompts in order, with a vertical bar before a native right prompt. See the raw record for editor controls, diagnostics, Git calls and the split replay.

## B · Noninteractive Bash behavior · 24 MATCH · 0 DIVERGENCE

| ID | Case | Mode | Niubash observation | Exit | Verdict | Reference |
|---|---|---|---|---:|---|---|
| [B01](runs/B01.json) | rc and hook stay dormant | cmd | `["unset", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B02](runs/B02.json) | stdin ignores active loader | stdin | `["none:none\n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B03](runs/B03.json) | script under a segment floor | script | `["none\n", ""]` | 17 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B04](runs/B04.json) | noninteractive source guard | cmd | `["empty", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B05](runs/B05.json) | explicit source order | cmd | `["elm> \n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B06](runs/B06.json) | switch via source then restore | stdin | `["oak> \n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B07](runs/B07.json) | failed theme load keeps last PS1 | script | `["8:elm> \n", "load failed\n"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B08](runs/B08.json) | sourcing returns the theme error | cmd | `["", "load failed\n"]` | 8 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B09](runs/B09.json) | PROMPT_COMMAND is data in scripts | script | `["ash\n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B10](runs/B10.json) | BASH_ENV theme | cmd | `["oak> \n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B11](runs/B11.json) | stdin explicit color in NO_COLOR | stdin | `["\u001b[95msea\u001b[0m \n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B12](runs/B12.json) | expand status after failure | cmd | `["err=1 \n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B13](runs/B13.json) | directory escapes | cmd | `["~/surf/sand/sand> \n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B14](runs/B14.json) | trailing newlines in a segment | cmd | `["azb\n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B15](runs/B15.json) | failing command with partial output | cmd | `["asawb\n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B16](runs/B16.json) | failure guard | cmd | `["aokb\n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B17](runs/B17.json) | deferred parameter default | cmd | `["[gray]\n[rose]\n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B18](runs/B18.json) | promptvars disabled | cmd | `["$(printf elm)$USER\n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B19](runs/B19.json) | multiline prompt under dumb | cmd | `["1\n2\r3\n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B20](runs/B20.json) | git absent, guarded expansion | cmd | `["[none]\n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B21](runs/B21.json) | slow git via prompt transform | cmd | `["lagoon\n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B22](runs/B22.json) | stderr from failing git | cmd | `["ab\n", "GIT_ERR\n"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B23](runs/B23.json) | partial git and fallback | cmd | `["wreck\nX\n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [B24](runs/B24.json) | no implicit git evaluation on exit | stdin | `["", ""]` | 5 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |

## P · Preview child · 14 MATCH · 5 DIVERGENCE

| ID | Case | Mode | Niubash observation | Exit | Verdict | Reference |
|---|---|---|---|---:|---|---|
| [P01](runs/P01.json) | opt-out gate | cmd | `["", ""]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P02](runs/P02.json) | interactive guard sees i | cmd | `["__NIU_PS1_BEGIN__\nkelp\n__NIU_PS1_END__\n", ""]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P03](runs/P03.json) | empty claim | cmd | `["", ""]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P04](runs/P04.json) | unset in hook | cmd | `["", ""]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P05](runs/P05.json) | noisy theme | cmd | `["warm\n__NIU_PS1_BEGIN__\nbrass\n__NIU_PS1_END__\n", ""]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P06](runs/P06.json) | claim in hook | cmd | `["__NIU_PS1_BEGIN__\nhook\n__NIU_PS1_END__\n", ""]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P07](runs/P07.json) | switch before EXIT | cmd | `["__NIU_PS1_BEGIN__\nwine\n__NIU_PS1_END__\ndone\n", ""]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P08](runs/P08.json) | status survives rendering | cmd | `["__NIU_PS1_BEGIN__\nink\n__NIU_PS1_END__\n", ""]` | 1 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P09](runs/P09.json) | two rows with cwd | cmd | `["__NIU_PS1_BEGIN__\npier\nsurf> \n__NIU_PS1_END__\n", ""]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P10](runs/P10.json) | error in middle segment | cmd | `["__NIU_PS1_BEGIN__\nitem\n__NIU_PS1_END__\n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) + UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P11](runs/P11.json) | missing git fallback | cmd | `["__NIU_PS1_BEGIN__\naXb\n__NIU_PS1_END__\n", ""]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) + UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P12](runs/P12.json) | slow git yields branch | cmd | `["__NIU_PS1_BEGIN__\nlagoon> \n__NIU_PS1_END__\n", ""]` | 0 | DIVERGENCE [minimum](reduced/RP12.json) · calls | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) + UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P13](runs/P13.json) | git stderr outside markers | cmd | `["__NIU_PS1_BEGIN__\nab\n__NIU_PS1_END__\n", "GIT_ERR\nGIT_ERR\n"]` | 0 | DIVERGENCE [minimum](reduced/RP13.json) · stderr, calls | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) + UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P14](runs/P14.json) | no prompt on failed source | cmd | `["", "load failed\n"]` | 8 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P15](runs/P15.json) | literal SGR in theme | cmd | `["__NIU_PS1_BEGIN__\n\u001b[31mred\u001b[0m\n__NIU_PS1_END__\n", ""]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P16](runs/P16.json) | hook counts expansions | cmd | `["__NIU_PS1_BEGIN__\nround1\n__NIU_PS1_END__\n", ""]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P17](runs/P17.json) | first draw changes state | cmd | `["__NIU_PS1_BEGIN__\nB\n__NIU_PS1_END__\n", ""]` | 0 | DIVERGENCE [minimum](reduced/RP17.json) · stdout | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) + UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P18](runs/P18.json) | initial failure then recovery | cmd | `["__NIU_PS1_BEGIN__\nready\n__NIU_PS1_END__\n", ""]` | 0 | DIVERGENCE [minimum](reduced/RP18.json) · stdout | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) + UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |
| [P19](runs/P19.json) | two distinct shell helpers | cmd | `["__NIU_PS1_BEGIN__\nend\n__NIU_PS1_END__\n", "ABAB"]` | 0 | DIVERGENCE [minimum](reduced/RP19.json) · stderr | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) + UNCALIBRATED Niubash 1.5.10 @ 9432a81c preview |

## S · Prompt switching and expansion · 17 MATCH · 2 DIVERGENCE

| ID | Case | Mode | Niubash observation | Exit | Verdict | Reference |
|---|---|---|---|---:|---|---|
| [S01](runs/S01.json) | last rc assignment | pty | `["two> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S02](runs/S02.json) | source then switch file | pty | `["oak> ", "elm> ", "oak> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S03](runs/S03.json) | dynamic palette | pty | `["[ice]> ", "[ash]> ", "[mist]> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S04](runs/S04.json) | prompt hook reclaims after manual edit | pty | `["wave", "wave"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S05](runs/S05.json) | remove hook then replace | pty | `["wave", "still"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S06](runs/S06.json) | hook counter every pass | pty | `["p1> ", "p2> ", "p3> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S07](runs/S07.json) | ordered hook array | pty | `["sunrise", "sunrise"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S08](runs/S08.json) | toggle promptvars | pty | `["[moon]> ", "[$(printf moon)]> ", "[moon]> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S09](runs/S09.json) | quoted path and basename | pty | `["[surf](~/surf)> ", "[sand](~/surf/sand)> ", "[surf](~/surf)> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S10](runs/S10.json) | command status crosses redraw | pty | `["[0]> ", "[1]> ", "[0]> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S11](runs/S11.json) | colored claim to plain | pty | `["\u001b[32mdew\u001b[0m> ", "clear"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S12](runs/S12.json) | multiline to one row | pty | `["top\r\nbase> ", "flat"]` | 0 | DIVERGENCE [minimum](reduced/RS12.json) · payload | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S13](runs/S13.json) | wide glyph and combining mark | pty | `["貝 é> ", "雨"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S14](runs/S14.json) | prompt number escape | pty | `["turn:2> ", "turn:2> ", "turn:3> "]` | 0 | DIVERGENCE [minimum](reduced/RS14.json) · payload | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S15](runs/S15.json) | status after theme function | pty | `["boot", "[7] "]` | 7 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S16](runs/S16.json) | hook uses previous status | pty | `["last=0> ", "last=1> ", "last=0> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S17](runs/S17.json) | explicit color with empty NO_COLOR | pty | `["\u001b[34mlow\u001b[0m"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S18](runs/S18.json) | explicit color with nonempty NO_COLOR | pty | `["\u001b[34mhigh\u001b[0m"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [S19](runs/S19.json) | stateful PS1 across actual passes | pty | `["A", "B"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |

## E · Failures and recovery · 13 MATCH · 0 DIVERGENCE

| ID | Case | Mode | Niubash observation | Exit | Verdict | Reference |
|---|---|---|---|---:|---|---|
| [E01](runs/E01.json) | empty failing substitution | pty | `["ab> ", "ab> "]` | 1 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E02](runs/E02.json) | partial text before nonzero | pty | `["xcuty> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E03](runs/E03.json) | segment stderr | pty | `["xy> ", "xy> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E04](runs/E04.json) | unavailable formatter | pty | `["xplainy"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E05](runs/E05.json) | failed source retains old claim | pty | `["oak> ", "oak> ", "elm> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E06](runs/E06.json) | hook fails without setting claim | pty | `["prior", "prior"]` | 1 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E07](runs/E07.json) | hook changes PS1 then fails | pty | `["new", "new"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E08](runs/E08.json) | failed first hook and recovery hook | pty | `["fixed"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E09](runs/E09.json) | conditional replacement after error | pty | `["rest"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E10](runs/E10.json) | fallback removed after tool loads | pty | `["[-] ", "[+] ", "[-] "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E11](runs/E11.json) | stderr in hook once per cycle | pty | `["ok", "ok"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E12](runs/E12.json) | one broken function among siblings | pty | `["LR> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [E13](runs/E13.json) | error during prompt expansion preserves status | pty | `["[0]> ", "[7]> "]` | 7 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |

## G · Git in external themes · 18 MATCH · 0 DIVERGENCE

| ID | Case | Mode | Niubash observation | Exit | Verdict | Reference |
|---|---|---|---|---:|---|---|
| [G01](runs/G01.json) | guarded git real | pty | `["[reef]> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G02](runs/G02.json) | guarded git absent | pty | `["[offline]> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G03](runs/G03.json) | guarded git fast | pty | `["[shoal]> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G04](runs/G04.json) | guarded git slow | pty | `["[lagoon]> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G05](runs/G05.json) | guarded git long | pty | `["[deep]> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G06](runs/G06.json) | guarded git fail | pty | `["[offline]> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G07](runs/G07.json) | guarded git partial | pty | `["[wreck\r\noffline]> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G08](runs/G08.json) | guarded git empty | pty | `["[]> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G09](runs/G09.json) | guarded git slowfail | pty | `["[offline]> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G10](runs/G10.json) | missing git, explicit availability check | pty | `["[nil]> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G11](runs/G11.json) | failed git diagnostic and no fallback | pty | `["LR> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G12](runs/G12.json) | timeout catches slow git | pty | `["alateb"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G13](runs/G13.json) | two segments on one draw | pty | `["lagoon/lagoon> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G14](runs/G14.json) | switch away from slow branch | pty | `["[lagoon]> ", "local", "local"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G15](runs/G15.json) | claim after missing git is replaced | pty | `["[offline]> ", "[rescued]> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G16](runs/G16.json) | failed git in prompt hook | pty | `["port", "port"]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G17](runs/G17.json) | slow hook status transport | pty | `["0/lagoon> ", "1/lagoon> "]` | 1 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [G18](runs/G18.json) | no_color aware external helper | pty | `["shoal> "]` | 0 | MATCH | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |

## F · Built-in prompt and switches · 36 MATCH · 0 DIVERGENCE

| ID | Case | Mode | Niubash observation | Exit | Verdict | Reference |
|---|---|---|---|---:|---|---|
| [F01](runs/F01.json) | factory cwd follows cd | pty | `["ivy@bay ~/surf % ", "ivy@bay ~/surf/sand % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F02](runs/F02.json) | home and basename | pty | `["ivy@bay ~/surf % ", "ivy@bay surf % ", "ivy@bay ~ % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F03](runs/F03.json) | absolute cwd selected by rc | pty | `["ivy@bay /tmp/c58-tl1neypk/surf % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F04](runs/F04.json) | legacy selector ignored | pty | `["ivy@bay ~/surf % ", "ivy@bay ~/surf % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c legacy |
| [F05](runs/F05.json) | obsolete TOML cannot claim | pty | `["ivy@bay ~/surf % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F06](runs/F06.json) | hook only | pty | `["ivy@bay ~/surf % ", "ivy@bay ~/surf % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F07](runs/F07.json) | unset releases claim | pty | `["thorn", "ivy@bay ~/surf % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F08](runs/F08.json) | empty releases claim to lean | pty | `["leaf", "╭─ ~/surf\n╰─ %"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F09](runs/F09.json) | seed wrapper and restoration | pty | `["(reef) ivy@bay ~/surf % ", "ivy@bay ~/surf % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c wrapper |
| [F10](runs/F10.json) | suffix wraps segment floor | pty | `["╭─ ~/surf\n╰─ %end"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c wrapper |
| [F11](runs/F11.json) | gitbash off Windows | pty | `["ivy@bay ~/surf % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c native git |
| [F12](runs/F12.json) | choose segments and reset | pty | `["ivy@bay ~/surf % ", "~/surf\|13:58", "ivy@bay ~/surf % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F13](runs/F13.json) | claim hides changed floor | pty | `["seed", "seed", "╭─ ~/surf\n╰─ %"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F14](runs/F14.json) | claim after native, then release | pty | `["╭─ ~/surf\n╰─ %", "over", "╭─ ~/surf\n╰─ %"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F15](runs/F15.json) | preset via rc | pty | `["╭─ ivy@bay ~/surf\n╰─ %"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F16](runs/F16.json) | lean into robbyrussell | pty | `["╭─ ~/surf\n╰─ %", "╭─ ivy@bay~/surf\n╰─ %"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F17](runs/F17.json) | classic into rainbow palette | pty | `["~/surf\|13:58", "~/surf\|13:58"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F18](runs/F18.json) | rainbow startup and status | pty | `["~/surf\|13:58", "~/surf\|✘ 1 13:58"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F19](runs/F19.json) | trim and fold | pty | `["╭─ ~/surf\n╰─ %"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F20](runs/F20.json) | right context and left character | pty | `["%\|ivy@bay"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F21](runs/F21.json) | swap sides | pty | `["%\|~/surf", "~/surf\|%"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F22](runs/F22.json) | mixed comma and space | pty | `["ivy@bay~/surf %"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F23](runs/F23.json) | newline and aliases | pty | `["╭─ 💻\n╰─ %"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F24](runs/F24.json) | status comes and goes | pty | `["%", "✘ 7%", "%"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F25](runs/F25.json) | two status locations | pty | `["%", "✘ 1%\|✘ 1"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F26](runs/F26.json) | time and execution duration | pty | `["%\|13:58", "0ms%\|13:58"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F27](runs/F27.json) | no jobs despite inherited count | pty | `["%"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F28](runs/F28.json) | unknown style diagnostic once | pty | `["ivy@bay ~/surf % ", "ivy@bay ~/surf % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F29](runs/F29.json) | bad preset defaults to classic | pty | `["~/surf\|13:58"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F30](runs/F30.json) | drop unknown left segment only | pty | `["~/surf %"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F31](runs/F31.json) | drop unknown right segment only | pty | `["%\|ivy@bay"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F32](runs/F32.json) | all names unknown on left | pty | `["\|~/surf"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F33](runs/F33.json) | invalid choice repaired live | pty | `["╭─ ~/surf\n╰─ %", "~/surf\|13:58", "╭─ ~/surf\n╰─ %"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F34](runs/F34.json) | hook empties prior claim | pty | `["ivy@bay ~/surf % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F35](runs/F35.json) | failure in unclaimed hook | pty | `["ivy@bay ~/surf % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |
| [F36](runs/F36.json) | hook fallback on missing tool | pty | `["╭─ ~/surf\n╰─ %"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c floor |

## L · Local plugin manager · 19 MATCH · 0 DIVERGENCE

| ID | Case | Mode | Niubash observation | Exit | Verdict | Reference |
|---|---|---|---|---:|---|---|
| [L01](runs/L01.json) | unselected source | pty | `["ivy@bay ~/surf % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L02](runs/L02.json) | enable local theme | pty | `["TIDE> "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L03](runs/L03.json) | replace selection | pty | `["DUSK> "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L04](runs/L04.json) | reconcile after switch | pty | `["TIDE> "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L05](runs/L05.json) | disable asset | pty | `["ivy@bay ~/surf % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L06](runs/L06.json) | disable source over segments | pty | `["╭─ ~/surf\n╰─ %"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L07](runs/L07.json) | rollback switch | pty | `["ivy@bay ~/surf % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L08](runs/L08.json) | rc wins | pty | `["net"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L09](runs/L09.json) | rc observes loaded selection | pty | `["dusk/DUSK> "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L10](runs/L10.json) | dynamic manager hook | pty | `["DAWN[0]> ", "DAWN[1]> "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L11](runs/L11.json) | no PS1 from theme | pty | `["╭─ ~/surf\n╰─ %"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L12](runs/L12.json) | sourced error before claim | pty | `["ivy@bay ~/surf % "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L13](runs/L13.json) | sourced error after claim | pty | `["EMBER> "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L14](runs/L14.json) | broken substitution among text | pty | `["MIST> "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L15](runs/L15.json) | release installed claim | pty | `["DUSK> ", "╭─ ~/surf\n╰─ %"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L16](runs/L16.json) | manager git absent | pty | `["S[port]> "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L17](runs/L17.json) | manager git slow | pty | `["S[lagoon]> "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L18](runs/L18.json) | manager git failure | pty | `["S[port]> "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |
| [L19](runs/L19.json) | manager color ownership | pty | `["FROST> "]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c plugins |

## N · Native Git on Linux · 7 MATCH · 0 DIVERGENCE

| ID | Case | Mode | Niubash observation | Exit | Verdict | Reference |
|---|---|---|---|---:|---|---|
| [N01](runs/N01.json) | no executable | pty | `["~/surf %"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c native git |
| [N02](runs/N02.json) | real worktree | pty | `["%"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c native git |
| [N03](runs/N03.json) | VCS alias | pty | `["ivy@bay%"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c native git |
| [N04](runs/N04.json) | delayed executable | pty | `["~/surf\|%"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c native git |
| [N05](runs/N05.json) | would fail | pty | `["💻"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c native git |
| [N06](runs/N06.json) | right delayed executable | pty | `["%\|~/surf"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c native git |
| [N07](runs/N07.json) | both sides | pty | `["%\|ivy@bay"]` | 0 | MATCH | UNCALIBRATED Niubash 1.5.10 @ 9432a81c native git |

## C · NO_COLOR · 0 MATCH · 12 DIVERGENCE

| ID | Case | Mode | Niubash observation | Exit | Verdict | Reference |
|---|---|---|---|---:|---|---|
| [C01](runs/C01.json) | template at startup | pty | `["ivy@bay ~/surf % "]` | 0 | DIVERGENCE [minimum](reduced/RC01.json) · sgr | UNCALIBRATED Niubash 1.5.10 @ 9432a81c no color |
| [C02](runs/C02.json) | lean floor | pty | `["╭─ ~/surf\n╰─ %"]` | 0 | DIVERGENCE [minimum](reduced/RC02.json) · sgr | UNCALIBRATED Niubash 1.5.10 @ 9432a81c no color |
| [C03](runs/C03.json) | rainbow after failure | pty | `["~/surf\|13:58", "~/surf\|✘ 1 13:58"]` | 0 | DIVERGENCE [minimum](reduced/RC03.json) · sgr | UNCALIBRATED Niubash 1.5.10 @ 9432a81c no color |
| [C04](runs/C04.json) | plain claim | pty | `["snow> "]` | 0 | DIVERGENCE [minimum](reduced/RC04.json) · sgr | UNCALIBRATED Niubash 1.5.10 @ 9432a81c no color |
| [C05](runs/C05.json) | claim suppresses own ANSI | pty | `["dry"]` | 0 | DIVERGENCE [minimum](reduced/RC05.json) · sgr | UNCALIBRATED Niubash 1.5.10 @ 9432a81c no color |
| [C06](runs/C06.json) | installed plain theme | pty | `["DUSK> "]` | 0 | DIVERGENCE [minimum](reduced/RC06.json) · sgr | UNCALIBRATED Niubash 1.5.10 @ 9432a81c no color |
| [C07](runs/C07.json) | empty failed segment releases claim | pty | `["ivy@bay ~/surf % "]` | 0 | DIVERGENCE [minimum](reduced/RC07.json) · sgr | UNCALIBRATED Niubash 1.5.10 @ 9432a81c no color |
| [C08](runs/C08.json) | dumb template | pty | `["ivy@bay ~/surf % "]` | 0 | DIVERGENCE [minimum](reduced/RC08.json) · sgr | UNCALIBRATED Niubash 1.5.10 @ 9432a81c no color |
| [C09](runs/C09.json) | dumb plain claim | pty | `["sand"]` | 0 | DIVERGENCE [minimum](reduced/RC09.json) · sgr | UNCALIBRATED Niubash 1.5.10 @ 9432a81c no color |
| [C10](runs/C10.json) | dumb git missing | pty | `["~/surf %"]` | 0 | DIVERGENCE [minimum](reduced/RC10.json) · sgr | UNCALIBRATED Niubash 1.5.10 @ 9432a81c no color |
| [C11](runs/C11.json) | right side only color | pty | `["%\|~/surf"]` | 0 | DIVERGENCE [minimum](reduced/RC11.json) · sgr | UNCALIBRATED Niubash 1.5.10 @ 9432a81c no color |
| [C12](runs/C12.json) | switch to native | pty | `["plain", "╭─ ~/surf\n╰─ %"]` | 0 | DIVERGENCE [minimum](reduced/RC12.json) · sgr | UNCALIBRATED Niubash 1.5.10 @ 9432a81c no color |

## D · Dumb terminal · 0 MATCH · 8 DIVERGENCE

| ID | Case | Mode | Niubash observation | Exit | Verdict | Reference |
|---|---|---|---|---:|---|---|
| [D01](runs/D01.json) | plain dumb prompt | pty | `["plain"]` | 0 | DIVERGENCE [minimum](reduced/RD01.json) · editor_csi | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [D02](runs/D02.json) | dumb fallback after git miss | pty | `["[offline]> "]` | 0 | DIVERGENCE [minimum](reduced/RD02.json) · editor_csi | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [D03](runs/D03.json) | dumb one-line switch | pty | `["red", "blue"]` | 0 | DIVERGENCE [minimum](reduced/RD03.json) · editor_csi | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [D04](runs/D04.json) | dumb status hook | pty | `["[0]", "[1]"]` | 0 | DIVERGENCE [minimum](reduced/RD04.json) · editor_csi | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [D05](runs/D05.json) | dumb + NO_COLOR adaptive | pty | `["plain"]` | 0 | DIVERGENCE [minimum](reduced/RD05.json) · editor_csi | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [D06](runs/D06.json) | wide dumb prompt | pty | `["水> "]` | 0 | DIVERGENCE [minimum](reduced/RD06.json) · editor_csi | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [D07](runs/D07.json) | dumb segment failure | pty | `["xy"]` | 0 | DIVERGENCE [minimum](reduced/RD07.json) · editor_csi | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
| [D08](runs/D08.json) | dumb explicit user color | pty | `["\u001b[31mfire\u001b[0m"]` | 0 | DIVERGENCE [minimum](reduced/RD08.json) · editor_csi | UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) |
