"""C58 Linux driver. No framework, network, user startup files or inherited env."""
import errno
import fcntl
import os
from pathlib import Path
import pty
import select
import struct
import subprocess as sp
import tempfile
import termios
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
NIU = ROOT / 'target/debug/niu'
BASH = Path('/usr/bin/bash')
GIT = '/usr/bin/git'
QUERY = b'\033[6n'
REPLY = b'\033[1;1R'
PASTE = b'\033[?2004h'
CLOCK = time.monotonic_ns


def terminal(argv, env, cwd, lines, split, cols):
    """Drive the actual editor. A second run gives fd 1 its own tty for attribution."""
    def pair():
        m, s = pty.openpty()
        fcntl.ioctl(s, termios.TIOCSWINSZ, struct.pack('HHHH', 24, cols, 0, 0))
        return m, s

    m, s = pair()
    aux, secondary = pair() if split else (m, s)

    def controlling():
        os.setsid()
        fcntl.ioctl(0, termios.TIOCSCTTY, 0)

    start = CLOCK()
    proc = sp.Popen(argv, stdin=s, stdout=secondary, stderr=s, env=env, cwd=cwd,
                    preexec_fn=controlling)
    for fd in {s, secondary}:
        os.close(fd)
    buffers = {fd: bytearray() for fd in {m, aux}}
    live = set(buffers)
    events = []

    def elapsed():
        return round((CLOCK() - start) / 1e6, 3)

    def send(data):
        written = os.write(m, data)
        assert written == len(data)
        events.append([elapsed(), 'in', data.decode()])

    def stop():
        raise RuntimeError((argv, lines, events, list(buffers.values())))

    try:
        # Each boundary is at the end of a settled prompt, before any key.
        # GNU dumb mode emits no bracketed-paste prefix, so wait for text.
        for line in [*lines, None]:
            deadline = time.monotonic() + 8
            part = bytearray()
            before = {fd: len(data) for fd, data in buffers.items()}
            while live:
                ready = False
                if line is not None:
                    if argv[0] == str(NIU):
                        display = buffers[m][before[m]:]
                        ready = (PASTE in buffers[aux][before[aux]:] and
                                 display.endswith((b'\033[?2026l', b'\033[?25h')))
                    elif env['TERM'] == 'dumb':
                        ready = bool(part.rsplit(b'\n', 1)[-1])
                    else:
                        ready = PASTE in part and bool(part.rsplit(PASTE, 1)[1])
                left = deadline - time.monotonic()
                if left <= 0:
                    stop()
                reads = select.select(list(live), [], [], min(left, .035 if ready else .5))[0]
                if ready and not reads:
                    break
                for fd in reads:
                    try:
                        block = os.read(fd, 65536)
                    except OSError as exc:
                        if exc.errno != errno.EIO:
                            raise
                        block = b''
                    if not block:
                        live.remove(fd)
                        continue
                    part.extend(block)
                    out = buffers[fd]
                    tail = bytes(out[-(len(QUERY)-1):]) + block
                    out.extend(block)
                    events.append([elapsed(), ('stdout' if fd == aux else 'stderr')
                                   if split else 'pty', len(block)])
                    for _ in range(tail.count(QUERY)):
                        send(REPLY)
            if line is not None:
                if not live:
                    stop()
                send(line.encode() + b'\r')
        code = proc.wait(timeout=3)
        result = dict(exit=code, events=events)
        if split:
            result.update(stdout=buffers[aux].decode(), stderr=buffers[m].decode())
        else:
            result.update(pty=buffers[m].decode())
        return result
    finally:
        for fd in buffers:
            os.close(fd)
        if proc.poll() is None:
            proc.kill()
            proc.wait()


def pipe(argv, env, cwd, data=b''):
    start = CLOCK()
    child = sp.run(argv, input=data, env=env, cwd=cwd, capture_output=True, timeout=9)
    return dict(argv=argv, ms=round((CLOCK() - start) / 1e6, 3),
                stdout=child.stdout.decode(), stderr=child.stderr.decode(),
                exit=child.returncode)


# A tiny local manager, recognized by layout. No ecosystem code downloaded.
MANAGER = '''case $- in *i*) ;; *) return ;; esac
if [[ -n $OSH_THEME ]]; then
    . "$OSH/themes/$OSH_THEME/$OSH_THEME.theme.sh"
fi
'''
THEMES = {
    'tide': "PS1='TIDE> '",
    'dusk': "PS1='DUSK> '",
    'dawn': """c58_hook() { PS1="DAWN[$?]> "; }
PROMPT_COMMAND=c58_hook""",
    'quiet': 'true',
    'crack': 'printf "theme-failed\\n" >&2; return 13',
    'mist': """PS1='M$(false)IST> '""",
    'frost': r"PS1='\[\e[36m\]FROST\[\e[0m\]> '",
    'ember': """PS1='EMBER> '; return 7""",
    'sail': """PS1='S[$(git branch --show-current 2>/dev/null || printf port)]> '""",
}


def install(home, env, cwd, steps):
    tree = home / 'shore'
    tree.mkdir()
    (tree / 'oh-my-bash.sh').write_text(MANAGER)
    for name, body in THEMES.items():
        folder = tree / 'themes' / name
        folder.mkdir(parents=True)
        (folder / (name + '.theme.sh')).write_text(body + '\n')
    log = []
    for args in [['add', str(tree)]] + [step.split() for step in steps]:
        result = pipe([str(NIU), 'plugin', *args], env, cwd)
        assert result['exit'] == 0, result
        log.append(result)
    for path in ('plugins.json', 'generated/plugins.niu'):
        file = home / '.niubash' / path
        log.append({path: file.read_text() if file.exists() else None})
    return log


def git_fixture(kind, home, cwd, env):
    # Real local repo even when the shell itself has no git on PATH.
    for args in (['init', '-q', '-b', 'reef'], ['-c', 'user.name=fixture', '-c',
                 'user.email=fixture@example.invalid', 'commit', '-q', '--allow-empty', '-m', 'seed']):
        sp.run([GIT, *args], env=env, cwd=cwd, check=True)
    if kind == 'real':
        return
    bindir = home / 'tools'
    bindir.mkdir()
    env['PATH'] = str(bindir)
    if kind == 'absent':
        return
    delay, output, code = {
        'fast': (0, 'shoal', 0), 'slow': (.23, 'lagoon', 0),
        'long': (2.25, 'deep', 0), 'slowfail': (.18, '', 42),
        'fail': (0, '', 42), 'empty': (0, '', 0), 'partial': (0, 'wreck', 9)
    }[kind]
    tool = bindir / 'git'
    tool.write_text(f'''#!/bin/sh
printf 'start %s\\n' "$*" >>"$HOME/calls"
/bin/sleep {delay}
if [ {code} -ne 0 ]; then printf 'GIT_ERR\\n' >&2; fi
if [ -n '{output}' ]; then printf '%s\\n' '{output}'; fi
printf 'finish %s\\n' {code} >>"$HOME/calls"
exit {code}
''')
    tool.chmod(0o755)


def once(c, binary, split):
    with tempfile.TemporaryDirectory(prefix='c58-') as folder:
        home = Path(folder)
        cwd = home / 'surf'
        cwd.mkdir()
        (cwd / 'sand').mkdir()
        env = dict(HOME=folder, USER='ivy', HOSTNAME='bay', TERM='xterm-256color',
                   LANG='C.UTF-8', PATH='/usr/bin:/bin', INPUTRC='/dev/null', TZ='UTC',
                   HISTFILE='/dev/null', GIT_CONFIG_NOSYSTEM='1')
        env.update(c.get('env', {}))
        rc = home / '.niubashrc'
        if 'rc' in c:
            rc.write_text(c['rc'] + '\n')
        for name, contents in c.get('files', {}).items():
            destination = home / name
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_text(contents + '\n')
        extra = {}
        if 'plugin' in c:
            extra['setup'] = install(home, env, cwd, c['plugin'])
        if 'git' in c:
            git_fixture(c['git'], home, cwd, env)
            extra['path_has_git'] = any((Path(p) / 'git').is_file()
                                        for p in env['PATH'].split(':'))
        argv = [str(binary)]
        mode = c['mode']
        if mode == 'pty':
            if binary == BASH:
                argv += ['--noprofile', '--rcfile', str(rc)]
            argv += ['-i']
            lines = c.get('lines', []) + [c.get('quit', 'exit 0')]
            result = terminal(argv, env, cwd, lines, split, c.get('cols', 120))
            result['argv'] = argv
        else:
            data = b''
            if mode == 'script':
                (cwd / 'check.sh').write_text(c['code'] + '\n')
                argv += ['check.sh']
            elif mode == 'stdin':
                data = (c['code'] + '\n').encode()
            else:
                argv += ['-c', c['code']]
            result = pipe(argv, env, cwd, data)
        if 'git' in c:
            calls = home / 'calls'
            extra['calls'] = calls.read_text().splitlines() if calls.exists() else []
        return dict(**result, **extra, env=env, cwd=str(cwd))


def observe(c, binary):
    run = once(c, binary, False)
    if c['mode'] == 'pty':
        run['split'] = once(c, binary, True)
    return run
