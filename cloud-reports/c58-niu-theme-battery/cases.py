"""Fresh input recipes. No outcomes or captured data are read here."""
from collections import Counter

cases = []
serial = Counter()


def add(group, name, ref='gnu', mode='pty', **kw):
    serial[group] += 1
    cases.append(dict(id=f'{group}{serial[group]:02d}', name=name, ref=ref, mode=mode, **kw))


def batch(name, code, mode='cmd', **kw):
    add('B', name, mode=mode, code=code, **kw)


source = {'a.sh': "PS1='oak> '", 'b.sh': "PS1='elm> '",
          'bad.sh': 'printf "load failed\\n" >&2; return 8'}
show = r"""printf '%s\n' "${PS1@P}" """
batch('rc and hook stay dormant', 'printf "%s" "${PS1-unset}"',
      rc='echo rc; PS1=wrong', env={'PROMPT_COMMAND': 'echo hook'})
batch('stdin ignores active loader', 'echo "${OSH_THEME-none}:${PS1-none}"',
      'stdin', plugin=['enable tide'], rc='echo startup')
batch('script under a segment floor', 'echo "${PS1-none}"; exit 17', 'script',
      env={'NIU_PROMPT_STYLE': 'segments', 'NIU_PROMPT_LEFT_ELEMENTS': 'git dir'}, git='fail')
batch('noninteractive source guard', '. ~/guard; printf "%s" "${PS1-empty}"',
      files={'guard': 'case $- in *i*) PS1=live ;; *) return ;; esac'})
batch('explicit source order', '. ~/a.sh; . ~/b.sh; ' + show, files=source)
batch('switch via source then restore', '. ~/a.sh; p=$PS1; . ~/b.sh; PS1=$p; ' + show,
      'stdin', files=source)
batch('failed theme load keeps last PS1', '. ~/b.sh; . ~/bad.sh; echo "$?:$PS1"',
      'script', files=source)
batch('sourcing returns the theme error', '. ~/bad.sh', files=source)
batch('PROMPT_COMMAND is data in scripts', "PS1=ash; PROMPT_COMMAND='PS1=fir'; " + show, 'script')
batch('BASH_ENV theme', show, env={'BASH_ENV': '$HOME/a.sh'}, files=source)
batch('stdin explicit color in NO_COLOR', r"PS1='\[\e[95m\]sea\[\e[0m\] '; " + show, 'stdin',
      env={'NO_COLOR': '1'})
batch('expand status after failure', "PS1='err=$? '; false; " + show)
batch('directory escapes', r"PS1='\w/\W> '; cd sand; " + show)
batch('trailing newlines in a segment', r"""PS1='a$(printf "z\n\n")b'; """ + show)
batch('failing command with partial output', "PS1='a$(printf saw; false)b'; " + show)
batch('failure guard', "PS1='a$(false || printf ok)b'; " + show)
batch('deferred parameter default', "PS1='[${paint:-gray}]'; " + show + '; paint=rose; ' + show)
batch('promptvars disabled', "shopt -u promptvars; PS1='$(printf elm)$USER'; " + show)
batch('multiline prompt under dumb', r"PS1='1\n2\r3'; " + show, env={'TERM': 'dumb'})
batch('git absent, guarded expansion', "PS1='[$(git branch 2>/dev/null || echo none)]'; " + show,
      git='absent')
batch('slow git via prompt transform', "PS1='$(git branch)'; " + show, git='slow')
batch('stderr from failing git', "PS1='a$(git branch)b'; " + show, git='fail')
batch('partial git and fallback', "PS1='$(git branch 2>/dev/null || printf X)'; " + show,
      git='partial')
batch('no implicit git evaluation on exit', "PS1='$(git branch)'; exit 5", 'stdin', git='slow')


def preview(name, code, prompt=None, before='', after='', err='', status=0, gate='1', **kw):
    block = '' if prompt is None else f'__NIU_PS1_BEGIN__\n{prompt}\n__NIU_PS1_END__\n'
    ref = 'render' if '$(' in code else 'preview'
    add('P', name, ref, 'cmd', code=code, env={'NIU_PRINT_RENDERED_PS1': gate},
        expected=dict(stdout=before + block + after, stderr=err, exit=status), **kw)


preview('opt-out gate', 'PS1=coral', gate='0')
preview('interactive guard sees i', 'case $- in *i*) PS1=kelp;; esac', 'kelp')
preview('empty claim', 'PS1=oak; PS1=')
preview('unset in hook', "PS1=old; PROMPT_COMMAND='unset PS1'")
preview('noisy theme', 'echo warm; PS1=brass', 'brass', before='warm\n')
preview('claim in hook', "PROMPT_COMMAND='PS1=hook'", 'hook')
preview('switch before EXIT', "PS1=oil; trap 'echo done' EXIT; PS1=wine", 'wine', after='done\n')
preview('status survives rendering', 'PS1=ink; false', 'ink', status=1)
preview('two rows with cwd', r"PS1='pier\n\W> '", 'pier\nsurf> ')
preview('error in middle segment', "PS1='it$(false)em'", 'item')
preview('missing git fallback', "PS1='a$(git branch 2>/dev/null || printf X)b'", 'aXb', git='absent')
preview('slow git yields branch', "PS1='$(git branch)> '", 'lagoon> ', git='slow')
preview('git stderr outside markers', "PS1='a$(git branch)b'", 'ab', git='fail', err='GIT_ERR\n')
preview('no prompt on failed source', '. ~/bad.sh', files=source, err='load failed\n', status=8)
preview('literal SGR in theme', r"PS1='\e[31mred\e[0m'", '\033[31mred\033[0m')
preview('hook counts expansions', """n=0; PROMPT_COMMAND='((++n)); PS1="round$n"'""", 'round1')


preview('first draw changes state', """PS1='$(if [[ -e flag ]]; then echo B; else : >flag; echo A; fi)'""", 'A')
preview('initial failure then recovery', """PS1='$(if [[ -e flag ]]; then echo ready; else : >flag; false; fi || echo retry)'""", 'retry')
preview('two distinct shell helpers', """PS1='$(printf A >&2)$(printf B >&2)end'""", 'end', err='AB')



def gnu(group, name, rc, lines=(), **kw):
    add(group, name, rc=rc, lines=list(lines), **kw)


gnu('S', 'last rc assignment', 'PS1=one; PS1="two> "')
gnu('S', 'source then switch file', '. ~/a.sh', ['. ~/b.sh', '. ~/a.sh'], files=source)
gnu('S', 'dynamic palette', "tone=ice; PS1='[$tone]> '", ['tone=ash', 'tone=mist'])
gnu('S', 'prompt hook reclaims after manual edit', "PROMPT_COMMAND='PS1=wave'", ['PS1=calm'])
gnu('S', 'remove hook then replace', "PROMPT_COMMAND='PS1=wave'", ['unset PROMPT_COMMAND; PS1=still'])
gnu('S', 'hook counter every pass', """n=0; PROMPT_COMMAND='((++n)); PS1="p$n> "'""", [':', 'false'])
gnu('S', 'ordered hook array', """PS1=x; PROMPT_COMMAND=('PS1=sun' 'PS1+=rise')""", ['true'])
gnu('S', 'toggle promptvars', "PS1='[$(printf moon)]> '", ['shopt -u promptvars', 'shopt -s promptvars'])
gnu('S', 'quoted path and basename', r"PS1='[\W](\w)> '", ['cd sand', 'cd ..'])
gnu('S', 'command status crosses redraw', "PS1='[$?]> '", ['false', ':'])
gnu('S', 'colored claim to plain', r"PS1='\[\e[32m\]dew\[\e[0m\]> '", ['PS1=clear'])
gnu('S', 'multiline to one row', r"PS1='top\nbase> '", ['PS1=flat'])
gnu('S', 'wide glyph and combining mark', "PS1='貝 e\u0301> '", ['PS1=雨'], cols=40)
gnu('S', 'prompt number escape', r"PS1='turn:\#> '", [':', ':'])
gnu('S', 'status after theme function', "pick() { PS1='[$?] '; return 7; }; PS1=boot", ['pick'], quit='exit $?')
gnu('S', 'hook uses previous status', """hook() { PS1="last=$?> "; }; PROMPT_COMMAND=hook""", ['false', 'true'])

gnu('S', 'explicit color with empty NO_COLOR', r"PS1='\[\e[34m\]low\[\e[0m\]'", env={'NO_COLOR': ''})
gnu('S', 'explicit color with nonempty NO_COLOR', r"PS1='\[\e[34m\]high\[\e[0m\]'", env={'NO_COLOR': '1'})
gnu('S', 'stateful PS1 across actual passes', "PS1='$(if [[ -e flag ]]; then echo B; else : >flag; echo A; fi)'", [':'])
gnu('E', 'empty failing substitution', "PS1='a$(false)b> '", ['false'], quit='exit $?')
gnu('E', 'partial text before nonzero', "PS1='x$(printf cut; exit 6)y> '")
gnu('E', 'segment stderr', "PS1='x$(echo SEG_ERR >&2; false)y> '", [':'])
gnu('E', 'unavailable formatter', "PS1='x$(c58_formatter 2>/dev/null || echo plain)y' ")
gnu('E', 'failed source retains old claim', '. ~/a.sh', ['. ~/bad.sh', '. ~/b.sh'], files=source)
gnu('E', 'hook fails without setting claim', 'PS1=prior; PROMPT_COMMAND=false', ['false'], quit='exit $?')
gnu('E', 'hook changes PS1 then fails', """PS1=old; PROMPT_COMMAND='PS1=new; false'""", [':'])
gnu('E', 'failed first hook and recovery hook', """PS1=old; PROMPT_COMMAND=('false' 'PS1=fixed')""")
gnu('E', 'conditional replacement after error', """PS1=rest; PROMPT_COMMAND='false && PS1=bad || PS1=rest'""")
gnu('E', 'fallback removed after tool loads', "PS1='[$(paint 2>/dev/null || echo -)] '",
    ['paint() { printf +; }', 'unset -f paint'])
gnu('E', 'stderr in hook once per cycle', """PS1=ok; PROMPT_COMMAND='echo SEG_ERR >&2; false'""", ['true'])
gnu('E', 'one broken function among siblings', "bad() { return 3; }; PS1='$(printf L)$(bad)$(printf R)> '")
gnu('E', 'error during prompt expansion preserves status', "PS1='[$?]$(false)> '", ['(exit 7)'], quit='exit $?')

branch = "PS1='[$(git branch --show-current 2>/dev/null || printf offline)]> '"
for kind in ('real', 'absent', 'fast', 'slow', 'long', 'fail', 'partial', 'empty', 'slowfail'):
    gnu('G', 'guarded git ' + kind, branch, git=kind)
gnu('G', 'missing git, explicit availability check',
    "PS1='[$(command -v git >/dev/null && git branch || printf nil)]> '", git='absent')
gnu('G', 'failed git diagnostic and no fallback', "PS1='L$(git status)R> '", git='fail')
gnu('G', 'timeout catches slow git', "PS1='a$(/usr/bin/timeout .06 git branch || printf late)b' ", git='slow')
gnu('G', 'two segments on one draw', "PS1='$(git a)/$(git b)> '", git='slow')
gnu('G', 'switch away from slow branch', branch, ['PS1=local', ':'], git='slow')
gnu('G', 'claim after missing git is replaced', branch, ['git() { printf rescued; }'], git='absent')
gnu('G', 'failed git in prompt hook', """hook() { PS1=$(git status 2>/dev/null) || PS1=port; }
PROMPT_COMMAND=hook""", ['false'], git='fail')
gnu('G', 'slow hook status transport', """hook() { local s=$?; PS1="$s/$(git status)> "; }
PROMPT_COMMAND=hook""", ['false'], git='slow', quit='exit $?')
gnu('G', 'no_color aware external helper', r"""paint() { if [[ -n $NO_COLOR ]]; then git branch; else printf '\033[32m'; fi; }
PS1='$(paint)> '""", env={'NO_COLOR': '1'}, git='fast')

# Documented native prompt. A "|" in expected separates left and right.
BASE = 'ivy@bay ~/surf % '
LEAN = '╭─ ~/surf\n╰─ %'
CLASSIC = '~/surf|<clock>'
PURE = '╭─ ivy@bay ~/surf\n╰─ %'
ROBBY = '╭─ ivy@bay~/surf\n╰─ %'
DUMB = {'TERM': 'dumb'}
NC = {'NO_COLOR': '1'}


def seg(left=None, right='()', preset='lean'):
    result = {'NIU_PROMPT_STYLE': 'segments', 'NIU_PROMPT_SEGMENT_PRESET': preset}
    if left is not None:
        result.update(NIU_PROMPT_LEFT_ELEMENTS=left, NIU_PROMPT_RIGHT_ELEMENTS=right)
    return result


def doc(group, name, expected, lines=(), rc='', ref='floor', **kw):
    assert len(expected) == len(lines) + 1
    add(group, name, ref, expected=expected, lines=list(lines), rc=rc, **kw)


def floor(name, *args, **kw):
    doc('F', name, *args, **kw)


floor('factory cwd follows cd', [BASE, 'ivy@bay ~/surf/sand % '], ['cd sand'])
floor('home and basename', [BASE, 'ivy@bay surf % ', 'ivy@bay ~ % '],
      ['export NIU_PROMPT_CWD_STYLE=basename', 'cd'])
floor('absolute cwd selected by rc', ['ivy@bay <cwd> % '], rc='NIU_PROMPT_CWD_STYLE=full')
floor('legacy selector ignored', [BASE, BASE], ['NIU_THEME=classic'], env={'NIU_THEME': 'pure'},
      ref='legacy')
floor('obsolete TOML cannot claim', [BASE], files={'.niubash/config.toml': '[shell]\nprompt_style="segments"'})
floor('hook only', [BASE, BASE], [':'], rc="PROMPT_COMMAND='echo SEG_ERR >&2'", marker=['SEG_ERR', 2])
floor('unset releases claim', ['thorn', BASE], ['unset PS1'], rc='PS1=thorn')
floor('empty releases claim to lean', ['leaf', LEAN], ['PS1='], rc='PS1=leaf', env=seg())
floor('seed wrapper and restoration', ['(reef) ' + BASE, BASE], ['PS1=$old'],
      rc='old=$PS1; PS1="(reef) $PS1"', ref='wrapper')
floor('suffix wraps segment floor', [LEAN + 'end'], rc='PS1=${PS1}end', env=seg(), ref='wrapper')
floor('gitbash off Windows', [BASE], env={'NIU_PROMPT_STYLE': 'gitbash'}, ref='native_git')
floor('choose segments and reset', [BASE, CLASSIC, BASE], ['export NIU_PROMPT_STYLE=segments',
                                                          'unset NIU_PROMPT_STYLE'])
floor('claim hides changed floor', ['seed', 'seed', LEAN],
      ['export NIU_PROMPT_STYLE=segments NIU_PROMPT_SEGMENT_PRESET=lean', 'unset PS1'], rc='PS1=seed')
floor('claim after native, then release', [LEAN, 'over', LEAN], ['PS1=over', 'unset PS1'], env=seg())
floor('preset via rc', [PURE], rc='export NIU_PROMPT_STYLE=segments NIU_PROMPT_SEGMENT_PRESET=pure')
floor('lean into robbyrussell', [LEAN, ROBBY], ['export NIU_PROMPT_SEGMENT_PRESET=robbyrussell'], env=seg())
floor('classic into rainbow palette', [CLASSIC, CLASSIC], ['NIU_PROMPT_SEGMENT_PRESET=rainbow'],
      env=seg(preset='classic'), palette=['44;37', '34'])
floor('rainbow startup and status', [CLASSIC, '~/surf|✘ 1 <clock>'], ['false'],
      env=seg(preset='rainbow'), palette=['34', '34'])
floor('trim and fold', [LEAN], env={'NIU_PROMPT_STYLE': ' SegMenTs ', 'NIU_PROMPT_SEGMENT_PRESET': 'LEAN'})
floor('right context and left character', ['%|ivy@bay'], env=seg('promptchar', 'context'))
floor('swap sides', ['%|~/surf', '~/surf|%'],
      ["NIU_PROMPT_LEFT_ELEMENTS=dir; NIU_PROMPT_RIGHT_ELEMENTS=promptchar"], env=seg('promptchar', 'dir'))
floor('mixed comma and space', ['ivy@bay~/surf %'], env=seg('context,dir promptchar'))
floor('newline and aliases', ['╭─ 💻\n╰─ %'], env=seg('(os-icon new_line prompt-char)'))
floor('status comes and goes', ['%', '✘ 7%', '%'], ['(exit 7)', 'true'], env=seg('status promptchar'))
floor('two status locations', ['%','✘ 1%|✘ 1'], ['false'], env=seg('status promptchar','status'))
floor('time and execution duration', ['%|<clock>', '<ms>%|<clock>'], [':'], env=seg('cmdexectime promptchar', 'time'))
floor('no jobs despite inherited count', ['%'], env={**seg('backgroundjobs promptchar'), 'NIU_BACKGROUND_JOBS': '4'})
floor('unknown style diagnostic once', [BASE, BASE], [':'], env={'NIU_PROMPT_STYLE': 'kelp'},
      marker=['NIU_PROMPT_STYLE must be', 1])
floor('bad preset defaults to classic', [CLASSIC], env=seg(preset='drift'),
      marker=['NIU_PROMPT_SEGMENT_PRESET must be', 1])
floor('drop unknown left segment only', ['~/surf %'], env=seg('dir shore promptchar'),
      marker=["unknown prompt segment 'shore'", 1])
floor('drop unknown right segment only', ['%|ivy@bay'], env=seg('promptchar', 'kelp,context'),
      marker=["unknown prompt segment 'kelp'", 1])
floor('all names unknown on left', ['|~/surf'], env=seg('kelp', 'dir'),
      marker=["unknown prompt segment 'kelp'", 1])
floor('invalid choice repaired live', [LEAN, CLASSIC, LEAN],
      ['NIU_PROMPT_SEGMENT_PRESET=warp', 'NIU_PROMPT_SEGMENT_PRESET=lean'], env=seg(),
      marker=['NIU_PROMPT_SEGMENT_PRESET must be', 1])
floor('hook empties prior claim', [BASE], rc="PS1=old; PROMPT_COMMAND='PS1='")
floor('failure in unclaimed hook', [BASE], rc='PROMPT_COMMAND=false')
floor('hook fallback on missing tool', [LEAN], env=seg(), git='absent',
      rc="""PS1=old; PROMPT_COMMAND='PS1=$(git status 2>/dev/null) || unset PS1'""")


def loader(name, steps, expected, *args, **kw):
    doc('L', name, expected, *args, ref='plugins', plugin=steps.split(',') if steps else [], **kw)


loader('unselected source', '', [BASE])
loader('enable local theme', 'enable tide', ['TIDE> '])
loader('replace selection', 'enable tide,enable dusk', ['DUSK> '])
loader('reconcile after switch', 'enable dusk,enable tide,sync', ['TIDE> '])
loader('disable asset', 'enable tide,disable tide', [BASE])
loader('disable source over segments', 'enable tide,disable oh-my-bash', [LEAN], env=seg())
loader('rollback switch', 'enable tide', [BASE], env={'NIU_PLUGIN_LOADER': 'off'})
loader('rc wins', 'enable tide', ['net'], rc='PS1=net')
loader('rc observes loaded selection', 'enable dusk', ['dusk/DUSK> '], rc='PS1="$OSH_THEME/$PS1"')
loader('dynamic manager hook', 'enable dawn', ['DAWN[0]> ', 'DAWN[1]> '], ['false'])
loader('no PS1 from theme', 'enable quiet', [LEAN], env=seg())
loader('sourced error before claim', 'enable crack', [BASE], marker=['theme-failed', 1])
loader('sourced error after claim', 'enable ember', ['EMBER> '])
loader('broken substitution among text', 'enable mist', ['MIST> '])
loader('release installed claim', 'enable dusk', ['DUSK> ', LEAN], ['unset PS1'], env=seg())
loader('manager git absent', 'enable sail', ['S[port]> '], git='absent')
loader('manager git slow', 'enable sail', ['S[lagoon]> '], git='slow')
loader('manager git failure', 'enable sail', ['S[port]> '], git='fail')
loader('manager color ownership', 'enable frost', ['FROST> '], palette=['36'])

for name, tool, left, right, expected in [
    ('no executable', 'absent', 'dir git promptchar', '()', '~/surf %'),
    ('real worktree', 'real', 'git promptchar', '()', '%'),
    ('VCS alias', 'fast', 'context vcs promptchar', '()', 'ivy@bay%'),
    ('delayed executable', 'slow', 'dir git', 'promptchar', '~/surf|%'),
    ('would fail', 'fail', 'git osicon', '()', '💻'),
    ('right delayed executable', 'long', 'promptchar', 'git dir', '%|~/surf'),
    ('both sides', 'partial', 'git promptchar', 'vcs context', '%|ivy@bay')
]:
    doc('N', name, [expected], env=seg(left, right), git=tool, ref='native_git')


def color(name, expected, env=None, **kw):
    doc('C', name, expected, env={**NC, **(env or {})}, ref='no_color', **kw)


color('template at startup', [BASE])
color('lean floor', [LEAN], seg())
color('rainbow after failure', [CLASSIC, '~/surf|✘ 1 <clock>'], seg(preset='rainbow'), lines=['false'])
color('plain claim', ['snow> '], rc="PS1='snow> '")
color('claim suppresses own ANSI', ['dry'], rc="if [[ -n $NO_COLOR ]]; then PS1=dry; else PS1=wet; fi")
color('installed plain theme', ['DUSK> '], plugin=['enable dusk'])
color('empty failed segment releases claim', [BASE], rc="PS1=$(false)")
color('dumb template', [BASE], DUMB)
color('dumb plain claim', ['sand'], DUMB, rc='PS1=sand')
color('dumb git missing', ['~/surf %'], {**DUMB, **seg('dir git promptchar')}, git='absent')
color('right side only color', ['%|~/surf'], seg('promptchar', 'dir'))
color('switch to native', ['plain', LEAN], seg(), rc='PS1=plain', lines=['unset PS1'])

# TERM=dumb cases compare actual terminal controls as well as prompt payloads.
gnu('D', 'plain dumb prompt', 'PS1=plain', env=DUMB)
gnu('D', 'dumb fallback after git miss', branch, env=DUMB, git='absent')
gnu('D', 'dumb one-line switch', 'PS1=red', ['PS1=blue'], env=DUMB)
gnu('D', 'dumb status hook', """PROMPT_COMMAND='PS1="[$?]"'""", ['false'], env=DUMB)
gnu('D', 'dumb + NO_COLOR adaptive', """if [[ $TERM == dumb || -n $NO_COLOR ]]; then PS1=plain; else PS1=rich; fi""",
    env={**DUMB, **NC})
gnu('D', 'wide dumb prompt', "PS1='水> '", env=DUMB, cols=40)
gnu('D', 'dumb segment failure', "PS1='x$(false)y'", env=DUMB)
gnu('D', 'dumb explicit user color', r"PS1='\[\e[31m\]fire\[\e[0m\]'", env=DUMB)
