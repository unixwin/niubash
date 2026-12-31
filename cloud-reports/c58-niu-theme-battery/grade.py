"""Offline comparison: no shell runs here. --write embeds verdicts in the raw records."""
import argparse
from collections import Counter
import json
from pathlib import Path
import re

from cases import cases
from collect import reference, save
from driver import HERE, PASTE, QUERY, REPLY

ON = PASTE.decode()
OFF = '\033[?2004l'
SGR = re.compile(r'\033\[[0-9;]*m')
CSI = re.compile(r'\033\[[0-?]*[ -/]*[@-~]')


def verify_events(c, a):
    channels = ['pty'] if 'pty' in a else ['stdout', 'stderr']
    sent = []
    counts = Counter()
    for t, channel, payload in a['events']:
        if channel == 'in':
            sent.append(payload)
        else:
            assert channel in channels
            counts[channel] += payload
    for channel in channels:
        assert counts[channel] == len(a[channel].encode())
    assert sent.count(REPLY.decode()) == sum(a[ch].count(QUERY.decode()) for ch in channels)
    assert [s for s in sent if s != REPLY.decode()] == [
        line + '\r' for line in c.get('lines', []) + [c.get('quit', 'exit 0')]]


def turns(a):
    """End a turn just before an actual command, never at a cursor reply."""
    stream = a['pty'].encode()
    start = end = 0
    for t, direction, value in a['events']:
        if direction == 'pty':
            end += value
            last_rx = t
        elif value != REPLY.decode():
            yield last_rx, stream[start:end].decode()
            start = end


def prompts(a, niu):
    """Extract the final idle frame of each turn. Don't match text in echoed input."""
    dumb = a['env']['TERM'] == 'dumb'
    for i, (ms, turn) in enumerate(turns(a)):
        if niu:
            prior, frame = turn.rsplit(ON, 1)
            if i:
                noise = prior.rsplit(OFF, 1)[1]
            else:
                noise = re.sub(r'Niubash [\d.]+\r\n', '', prior, count=1)
            assert '\033[?25h' in frame
            right = ''
            if dumb:
                left = frame.rsplit('\033[J', 1)[1].split('\033[?25h')[0]
            else:
                contents = frame.split('\033[92m', 1)[1]
                left, tail = contents.split('\033[39m\033[35m', 1)
                right_match = re.match(r'\0337\033\[\d+;\d+H(.*?)\0338', tail, re.S)
                if right_match:
                    right = right_match[1]
            frame = ON + frame
        elif dumb:
            # All GNU dumb-mode test claims here are one line, with no hooks
            # printing diagnostics. Remove only the previous command echo.
            frame = turn.split('\r\n', 1)[1] if i else turn
            left, right, noise = frame, '', ''
        else:
            prior, frame = turn.rsplit(ON, 1)
            noise = prior.rsplit(OFF + '\r', 1)[1] if i else prior
            left, right = frame, ''
        yield dict(left=left, right=right, noise=noise, ms=ms,
                   controls=CSI.findall(frame.replace(left, '', 1) if left else frame),
                   sgr=SGR.findall(frame))


def view(c, a, niu):
    if 'git' in c:
        assert a['path_has_git'] == (c['git'] != 'absent')
    if c['mode'] != 'pty':
        return {k: a[k] for k in ('stdout', 'stderr', 'exit', 'calls') if k in a}
    verify_events(c, a)
    verify_events(c, a['split'])
    assert a['exit'] == a['split']['exit']
    assert a.get('calls') == a['split'].get('calls')
    frames = list(prompts(a, niu))
    result = dict(exit=a['exit'])
    if 'calls' in a:
        result['calls'] = a['calls']
    if c['ref'] == 'gnu':
        result['payload'] = [f['left'] for f in frames]
        result['diagnostics'] = [f['noise'] for f in frames]
        if a['env']['TERM'] == 'dumb':
            result['editor_csi'] = [f['controls'] for f in frames]
    else:
        result['visible'] = []
        for f in frames:
            prompt = f['left'] + (('|' + f['right']) if f['right'] else '')
            result['visible'].append(SGR.sub('', prompt).replace('\r\n', '\n'))
        if 'palette' in c:
            result['palette'] = [SGR.findall(f['left'])[0][2:-1] for f in frames]
        if 'marker' in c:
            result['diagnostic_count'] = sum(f['noise'].count(c['marker'][0]) for f in frames)
        if c['ref'] == 'no_color':
            result['sgr'] = [f['sgr'] for f in frames]
    return result


def contract(c):
    if c['mode'] != 'pty':
        return c['expected']
    result = dict(exit=0, visible=c['expected'])
    if 'marker' in c:
        result['diagnostic_count'] = c['marker'][1]
    if 'palette' in c:
        result['palette'] = c['palette']
    if c['ref'] == 'no_color':
        result['sgr'] = [[] for _ in c['expected']]
    if 'git' in c:
        result['calls'] = []
        if 'plugin' in c and c['git'] in ('slow', 'fail'):
            code = 0 if c['git'] == 'slow' else 42
            result['calls'] = ['start branch --show-current', f'finish {code}']
    return result


def visible_matches(actual, expected, cwd):
    # Compare the literal layout, allowing only the three declared dynamic fields.
    def match(value, spec):
        regex = (re.escape(spec).replace('<clock>', r'(?:[01]\d|2[0-3]):[0-5]\d')
                 .replace('<ms>', r'\d+ms').replace('<cwd>', re.escape(cwd)))
        return re.fullmatch(regex, value)
    return len(actual) == len(expected) and all(match(a, e) for a, e in zip(actual, expected))


def grade(row, meta):
    c = row['case']
    assert row['reference'] == reference(c, meta)
    actual = view(c, row['niu'], True)
    target = view(c, row['gnu'], False) if 'gnu' in row else contract(c)
    if c['ref'] == 'render' and 'expected' in c:
        assert all(target[k] == value for k, value in c['expected'].items())
    assert set(target) == set(actual)
    failures = []
    for k in target:
        ok = (visible_matches(actual[k], target[k], row['niu']['cwd']) if k == 'visible'
              else actual[k] == target[k])
        if not ok:
            failures.append(k)
    return dict(verdict='DIVERGENCE' if failures else 'MATCH', differences=failures,
                actual=actual, target=target)


def process(folder, specs, write=False):
    meta = json.loads((folder / 'versions.json').read_text())
    assert {p.stem for p in folder.glob('*.json')} == {'versions', *(c['id'] for c in specs)}
    rows = []
    for c in specs:
        path = folder / (c['id'] + '.json')
        row = json.loads(path.read_text())
        assert row['case'] == c, path
        result = grade(row, meta)
        if write:
            row['comparison'] = result
            save(path, row)
        else:
            assert result == row['comparison'], path
        rows.append(row)
    return rows


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('folder', type=Path, default=HERE / 'runs', nargs='?')
    parser.add_argument('--write', action='store_true')
    args = parser.parse_args()
    rows = process(args.folder, cases, args.write)
    print(Counter(r['comparison']['verdict'] for r in rows))
    for row in rows:
        d = row['comparison']['differences']
        if d:
            print(row['case']['id'], row['reference'], 'DIVERGENCE', d)
