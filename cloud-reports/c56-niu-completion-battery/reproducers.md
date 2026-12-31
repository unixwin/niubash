# C56 · Reduced completion cases

Each heading identifies a witness linked from the [case index](../c56-niu-completion-battery.md#case-index). The IDs beneath it are the original cases it reproduces. All results below come from new sessions. [minimized.jsonl](minimized.jsonl) contains the exact PTY, stdout, stderr, exit status and inputs. Use `python3 verify.py mR17` in this directory to inspect a full record.

For PTY probes, use a fresh directory with only the listed files. A trailing slash denotes a directory. Apply the environment, inputrc and rc entries before typing. The quoted input is a JSON string, including any final space. Press Tab once unless specified. After observing the last frame, clear the line and issue bare `exit`. The status is the shell process result.

Lines, rows and callback values are JSON strings. The cursor counts cells after the prompt. Row numbers are offsets above (negative) or below (positive) the active line. No rows or callback text are shown when absent. BEL counts are per Tab, callback logs cumulative. The marker `| ` is part of the visible menu.

### mB08

**Filter keeps the exact current word** · B08

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Script   compgen -W 'a ab' -X '&' a

Niubash  status 0
  stdout "a\nab\n"
  stderr ""

Reference  status 0
  stdout "ab\n"
  stderr ""
```

### mB22

**Glob disjoint from current word** · B22

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Files    ["a"]
Script   compgen -G a b

Niubash  status 1
  stdout ""
  stderr ""

Reference  status 0
  stdout "a\n"
  stderr ""
```

### mB25

**Warning prefix only** · B25

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Script   f(){ COMPREPLY=(x); }; compgen -F f

Niubash  status 0
  stdout "x\n"
  stderr "niu: line 1: compgen: warning: -F option may not work as you expect\n"

Reference  status 0
  stdout "x\n"
  stderr "/bin/bash: line 1: compgen: warning: -F option may not work as you expect\n"
```

### mB34

**Extra fullquote field** · B34

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Script   complete -f q;compopt q

Niubash  status 0
  stdout "compopt +o bashdefault +o default +o dirnames +o filenames +o fullquote +o noquote +o nosort +o nospace +o plusdirs q\n"
  stderr ""

Reference  status 0
  stdout "compopt +o bashdefault +o default +o dirnames +o filenames +o noquote +o nosort +o nospace +o plusdirs q\n"
  stderr ""
```

### mT03

**Unmatched argument, no spec needed** · T03, T10, T11, O13, O22, O23, C18, C20, R24, R25

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Type     "q "  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q "  cursor 2  BEL 0

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 1
```

### mT04

**Unmatched command** · T04

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Type     "qf"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "qf"  cursor 2  BEL 0

Reference  status 0
  Tab 1  line "qf"  cursor 2  BEL 1
```

### mT06

**Tab identifiers, no previous arguments needed** · T06, T07, R07

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       f(){ echo $COMP_TYPE $COMP_KEY > ../calls; COMPREPLY=(x); }; complete -F f q
Type     "q "  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q x "  cursor 4  BEL 0
         callback "0 0\n"

Reference  status 0
  Tab 1  line "q x "  cursor 4  BEL 0
         callback "9 9\n"
```

### mT21

**Retry leaves status 124** · T21

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       f(){ complete -W a q; return 124; }; complete -F f q
Type     "q "  then Tab at 80 columns

Niubash  status 124
  Tab 1  line "q a "  cursor 4  BEL 0

Reference  status 0
  Tab 1  line "q a "  cursor 4  BEL 0
```

### mT24

**Equals loses left side and key IDs differ** · T24

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       f(){ echo $COMP_TYPE $COMP_KEY > ../calls; COMPREPLY=(x); }; complete -F f q
Type     "q a=b"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q x "  cursor 4  BEL 0
         callback "0 0\n"

Reference  status 0
  Tab 1  line "q a=x "  cursor 6  BEL 0
         callback "9 9\n"
```

### mT25

**Completion leaves status one** · T25

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       f(){ COMPREPLY=(x); return 1; }; complete -F f q
Type     "q "  then Tab at 80 columns

Niubash  status 1
  Tab 1  line "q x "  cursor 4  BEL 0

Reference  status 0
  Tab 1  line "q x "  cursor 4  BEL 0
```

### mT26

**Callback count on second Tab** · T26

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       f(){ echo x >> ../calls; COMPREPLY=(a b); }; complete -F f q
Type     "q "  then Tab twice at 80 columns

Niubash  status 0
  Tab 1  line "| q a "  cursor 6  BEL 0
         row +1  "a                                        b"
         callback "x\n"
  Tab 2  line "| q b "  cursor 6  BEL 0
         row +1  "a                                        b"
         callback "x\n"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 1
         callback "x\n"
  Tab 2  line "q "  cursor 2  BEL 0
         row -1  "a  b"
         callback "x\nx\n"
```

### mL01

**Default ambiguity** · L01

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       complete -W 'a b' q
Type     "q "  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "| q a "  cursor 6  BEL 0
         row +1  "a                                        b"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 1
```

### mL02

**Default common prefix** · L02

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       complete -W 'xa xb' q
Type     "q "  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "| q xa "  cursor 7  BEL 0
         row +1  "xa                                       xb"

Reference  status 0
  Tab 1  line "q x"  cursor 3  BEL 1
```

### mL03

**Cycle versus relist** · L03

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       complete -W 'a b' q
Type     "q "  then Tab twice at 80 columns

Niubash  status 0
  Tab 1  line "| q a "  cursor 6  BEL 0
         row +1  "a                                        b"
  Tab 2  line "| q b "  cursor 6  BEL 0
         row +1  "a                                        b"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 1
  Tab 2  line "q "  cursor 2  BEL 0
         row -1  "a  b"
```

### mL04

**Narrow wrapping** · L04

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set show-all-if-ambiguous on'; complete -W 'a b cccc' q
Type     "q "  then Tab at 18 columns

Niubash  status 0
  Tab 1  line "| q a "  cursor 6  BEL 0
         row +1  "a     b     cccc"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -2  "a     cccc"
         row -1  "b"
```

### mL05

**Exact width boundary** · L05

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set show-all-if-ambiguous on'; complete -W 'a b cccc d' q
Type     "q "  then Tab at 24 columns

Niubash  status 0
  Tab 1  line "| q a "  cursor 6  BEL 0
         row +1  "a     b     cccc     d"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -2  "a     cccc"
         row -1  "b     d"
```

### mL06

**Just past boundary** · L06

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set show-all-if-ambiguous on'; complete -W 'a b cccc d' q
Type     "q "  then Tab at 25 columns

Niubash  status 0
  Tab 1  line "| q a "  cursor 6  BEL 0
         row +1  "a     b     cccc     d"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -1  "a     b     cccc  d"
```

### mL07

**Different row count** · L07

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set show-all-if-ambiguous on'; complete -W 'a b cccc d e f g' q
Type     "q "  then Tab at 38 columns

Niubash  status 0
  Tab 1  line "| q a "  cursor 6  BEL 0
         row +1  "a     b     cccc    d    e    f    g"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -2  "a     cccc  e     g"
         row -1  "b     d     f"
```

### mL08

**Wide padding** · L08

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set show-all-if-ambiguous on'; complete -W 'a b' q
Type     "q "  then Tab at 90 columns

Niubash  status 0
  Tab 1  line "| q a "  cursor 6  BEL 0
         row +1  "a                                             b"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -1  "a  b"
```

### mL09

**Common prefix with immediate list** · L09

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set show-all-if-ambiguous on'; complete -W 'xa xb' q
Type     "q "  then Tab at 48 columns

Niubash  status 0
  Tab 1  line "| q xa "  cursor 7  BEL 0
         row +1  "xa                       xb"

Reference  status 0
  Tab 1  line "q x"  cursor 3  BEL 0
         row -1  "xa  xb"
```

### mL10

**Horizontal order** · L10

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set show-all-if-ambiguous on'; bind 'set print-completions-horizontally on'; complete -W 'aa bb cccc dd ee ff' q
Type     "q "  then Tab at 25 columns

Niubash  status 0
  Tab 1  line "| q aa "  cursor 7  BEL 0
         row +1  "aa   bb  cccc  dd  ee  ff"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -2  "aa    bb    cccc  dd"
         row -1  "ee    ff"
```

### mL11

**Column cap** · L11

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set show-all-if-ambiguous on'; bind 'set completion-display-width 19'; complete -W 'a b cccc d' q
Type     "q "  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "| q a "  cursor 6  BEL 0
         row +1  "a                   b                   cccc                   d"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -2  "a     cccc"
         row -1  "b     d"
```

### mL12

**Unmodified-only setting** · L12

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set show-all-if-unmodified on'; complete -W 'a b' q
Type     "q "  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "| q a "  cursor 6  BEL 0
         row +1  "a                                        b"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -1  "a  b"
```

### mL13

**Unsorted order** · L13

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set show-all-if-ambiguous on'; complete -o nosort -W 'b a' q
Type     "q "  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "| q b "  cursor 6  BEL 0
         row +1  "b                                        a"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -1  "b  a"
```

### mL14

**Wide glyph** · L14

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set show-all-if-ambiguous on'; complete -W 'a 一' q
Type     "q "  then Tab at 23 columns

Niubash  status 0
  Tab 1  line "| q a "  cursor 6  BEL 0
         row +1  "a           一"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -1  "a   一"
```

### mL15

**Combining mark** · L15

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set show-all-if-ambiguous on'; complete -W 'a ccccc é' q
Type     "q "  then Tab at 21 columns

Niubash  status 0
  Tab 1  line "| q a "  cursor 6  BEL 0
         row +1  "a      ccccc     é"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -2  "a      é"
         row -1  "ccccc"
```

### mL16

**Multibyte glyph** · L16

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set show-all-if-ambiguous on'; complete -W 'a b ccccc π' q
Type     "q "  then Tab at 24 columns

Niubash  status 0
  Tab 1  line "| q a "  cursor 6  BEL 0
         row +1  "a     b     ccccc    π"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -2  "a      ccccc"
         row -1  "b      π"
```

### mL17

**Abbreviated prefix** · L17

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set show-all-if-ambiguous on'; bind 'set completion-prefix-display-length 3'; complete -W 'abcda abcdb' q
Type     "q "  then Tab at 38 columns

Niubash  status 0
  Tab 1  line "| q abcda "  cursor 10  BEL 0
         row +1  "abcda               abcdb"

Reference  status 0
  Tab 1  line "q abcd"  cursor 6  BEL 0
         row -1  "...a  ...b"
```

### mL18

**GNU style, missing first list** · L18, L23

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Env      NIU_COMPLETION_STYLE=gnu
RC       bind 'set show-all-if-ambiguous on'; complete -W 'a b' q
Type     "q "  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q "  cursor 2  BEL 0

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -1  "a  b"
```

### mL19

**GNU style, second list placement** · L19

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Env      NIU_COMPLETION_STYLE=gnu
RC       complete -W 'a b' q
Type     "q "  then Tab twice at 80 columns

Niubash  status 0
  Tab 1  line "q "  cursor 2  BEL 0
  Tab 2  line "q "  cursor 2  BEL 0
         row +1  "a  b"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 1
  Tab 2  line "q "  cursor 2  BEL 0
         row -1  "a  b"
```

### mL20

**Cycle setting** · L20

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Env      NIU_COMPLETION_INTERACTION=cycle
RC       bind 'set show-all-if-ambiguous on'; complete -W 'a b' q
Type     "q "  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "| q a "  cursor 6  BEL 0
         row +1  "a                                        b"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -1  "a  b"
```

### mL21

**Directory marker with one file** · L21

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Files    ["b/", "a"]
RC       bind 'set show-all-if-ambiguous on'
Type     "q "  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "| q b/"  cursor 6  BEL 0
         row +1  "b/                                        a"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -1  "a  b/"
```

### mL22

**Basenames in directory** · L22

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Files    ["d/a", "d/b/"]
RC       bind 'set show-all-if-ambiguous on'
Type     "q d/"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "| q d/b/"  cursor 8  BEL 0
         row +1  "b/                                        a"

Reference  status 0
  Tab 1  line "q d/"  cursor 4  BEL 0
         row -1  "a  b/"
```

### mL24

**Insert setting** · L24

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Env      NIU_COMPLETION_INTERACTION=insert
RC       bind 'set show-all-if-ambiguous on'; complete -W 'a b' q
Type     "q "  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "| q "  cursor 4  BEL 0
         row +1  "a                   b"

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -1  "a  b"
```

### mL25

**Startup setting, GNU style** · L25

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Env      NIU_COMPLETION_STYLE=gnu
Inputrc  set show-all-if-ambiguous on
RC       complete -W 'a b' q
Type     "q "  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q "  cursor 2  BEL 0

Reference  status 0
  Tab 1  line "q "  cursor 2  BEL 0
         row -1  "a  b"
```

### mP16

**Comma after opening brace** · P16

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Files    ["a{,"]
Type     "q a"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q a\\{, "  cursor 7  BEL 0

Reference  status 0
  Tab 1  line "q a\\{\\, "  cursor 8  BEL 0
```

### mP21

**Colon** · P21

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Files    ["a:"]
Type     "q a"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q a: "  cursor 5  BEL 0

Reference  status 0
  Tab 1  line "q a\\: "  cursor 6  BEL 0
```

### mP22

**Equals** · P22

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Files    ["a="]
Type     "q a"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q a= "  cursor 5  BEL 0

Reference  status 0
  Tab 1  line "q a\\= "  cursor 6  BEL 0
```

### mP35

**Leading hyphen inhibits file** · P35, O18

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Files    ["-a"]
Type     "q -"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q -"  cursor 3  BEL 0

Reference  status 0
  Tab 1  line "q -a "  cursor 5  BEL 0
```

### mO04

**Ambiguous switches** · O04

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       complete -W '-a -b' q
Type     "q -"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "| q -a "  cursor 7  BEL 0
         row +1  "-a                                       -b"

Reference  status 0
  Tab 1  line "q -"  cursor 3  BEL 1
```

### mO07

**Missing suffix** · O07

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       complete -S = -W a q
Type     "q a"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q a "  cursor 4  BEL 0

Reference  status 0
  Tab 1  line "q a= "  cursor 5  BEL 0
```

### mO08

**Missing prefix** · O08

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       complete -P - -W a q
Type     "q a"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q a "  cursor 4  BEL 0

Reference  status 0
  Tab 1  line "q -a "  cursor 5  BEL 0
```

### mO12

**Word list loses left side of equals** · O12

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       complete -W b q
Type     "q a=b"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q b "  cursor 4  BEL 0

Reference  status 0
  Tab 1  line "q a=b "  cursor 6  BEL 0
```

### mO15

**File action loses left side of equals** · O15

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Files    ["b"]
RC       complete -f q
Type     "q a=b"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q b "  cursor 4  BEL 0

Reference  status 0
  Tab 1  line "q a=b "  cursor 6  BEL 0
```

### mO20

**Native version switch** · O20

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Type     "ls --v"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "ls --version "  cursor 13  BEL 0

Reference  status 0
  Tab 1  line "ls --v"  cursor 6  BEL 1
```

### mO21

**Native help switch** · O21

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Type     "printf --h"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "printf --help "  cursor 14  BEL 0

Reference  status 0
  Tab 1  line "printf --h"  cursor 10  BEL 1
```

### mC01

**File folding even without settings** · C01, C02, C05, C12, C13, C19, C23

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Files    ["A"]
Type     "q a"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q A "  cursor 4  BEL 0

Reference  status 0
  Tab 1  line "q a"  cursor 3  BEL 1
```

### mC09

**Two casings** · C09

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Files    ["A", "ab"]
RC       bind 'set completion-ignore-case on'; bind 'set show-all-if-ambiguous on'
Type     "q a"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "| q A "  cursor 6  BEL 0
         row +1  "A                                        ab"

Reference  status 0
  Tab 1  line "q a"  cursor 3  BEL 0
         row -1  "A   ab"
```

### mC10

**Accent case pair** · C10

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Files    ["É"]
RC       bind 'set completion-ignore-case on'
Type     "q é"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q é"  cursor 3  BEL 0

Reference  status 0
  Tab 1  line "q É "  cursor 4  BEL 0
```

### mC11

**Dash and underscore** · C11

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Files    ["a_"]
RC       bind 'set completion-ignore-case on'; bind 'set completion-map-case on'
Type     "q a-"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q a-"  cursor 4  BEL 0

Reference  status 0
  Tab 1  line "q a_ "  cursor 5  BEL 0
```

### mC14

**Word list folding** · C14

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set completion-ignore-case on'; complete -W A q
Type     "q a"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q A "  cursor 4  BEL 0

Reference  status 0
  Tab 1  line "q a"  cursor 3  BEL 1
```

### mC22

**Startup folding on a word list** · C22

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Inputrc  set completion-ignore-case on
RC       complete -W A q
Type     "q a"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q A "  cursor 4  BEL 0

Reference  status 0
  Tab 1  line "q a"  cursor 3  BEL 1
```

### mC15

**Switch folding** · C15

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
RC       bind 'set completion-ignore-case on'; complete -W -A q
Type     "q -a"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q -A "  cursor 5  BEL 0

Reference  status 0
  Tab 1  line "q -a"  cursor 4  BEL 1
```

### mR17

**Clobber dispatches function instead of file** · R17

DIVERGENCE · UNCALIBRATED GNU bash, version 5.2.37(1)-release (x86_64-pc-linux-gnu) / embedded Readline rl_library_version=8.1 rl_readline_version=0x0802

```text
Files    ["aa"]
RC       f(){ echo x > ../calls; COMPREPLY=(x); }; complete -F f q
Type     "q >| a"  then Tab at 80 columns

Niubash  status 0
  Tab 1  line "q >| x "  cursor 7  BEL 0
         callback "x\n"

Reference  status 0
  Tab 1  line "q >| aa "  cursor 8  BEL 0
```
