"""Re-execute one symptom-preserving reduction for EVERY divergent input."""
import argparse
import json
from pathlib import Path

from cases import BASE, DUMB, NC, cases
from collect import collect
from driver import HERE
from grade import process


def reduce(c):
    key = c['id']
    m = dict(id='R' + key, reduced_from=key, mode=c['mode'], ref=c['ref'])
    if key.startswith('P'):
        m['env'] = c['env']
        if key in ('P12', 'P13'):
            m.update(code="PS1='$(git)'", git='fast' if key == 'P12' else 'fail',
                     name='Keep logged executable, remove args, latency and prompt literals')
        elif key == 'P17':
            m.update(code="PS1='$((++i))'", name='Replace file state with a single increment')
        elif key == 'P18':
            m.update(code="PS1='$(test -f f||echo a;>f)'",
                     name='One failed test, fallback byte and empty file to flip the next test')
        elif key == 'P19':
            m.update(code="PS1='$(echo >&2)'", name='One empty line on stderr')
    elif key in ('S12', 'S14'):
        m.update(rc=r"PS1='\n'" if key == 'S12' else r"PS1='\#'",
                 name='Keep the escape alone on the very first prompt')
    elif key.startswith('D'):
        m.update(rc='PS1=x', env=DUMB, name='Only dumb and the shortest nonempty plain claim')
    elif key.startswith('C'):
        # Preserve the distinction between SGR produced around a plain PS1,
        # template/segment styling, and just an editor reset on a dumb tty.
        m.update(env=dict(NC), expected=[BASE], name='Bare native startup under NO_COLOR')
        if c['env'].get('TERM') == 'dumb':
            m['env'].update(DUMB)
        if key in {'C04', 'C05', 'C06', 'C09', 'C12'}:
            m.update(rc='PS1=x', expected=['x'], name='One unstyled byte under NO_COLOR')
    assert 'name' in m, key
    return m


def verify(folder, capture=False):
    originals = process(folder / 'runs', cases)
    divergent = {r['case']['id']: r for r in originals if r['comparison']['differences']}
    short = [reduce(r['case']) for r in divergent.values()]
    dest = folder / 'reduced'
    if capture:
        collect(dest, short)
    assert json.loads((dest / 'versions.json').read_text()) == json.loads(
        (folder / 'runs/versions.json').read_text())
    for row in process(dest, short, capture):
        key = row['case']['reduced_from']
        original = divergent[key]['comparison']
        small = row['comparison']
        assert original['differences'] == small['differences'], key
        got, want = small['actual'], small['target']
        if key.startswith('D'):
            assert got['editor_csi'][0] == original['actual']['editor_csi'][0]
        if key.startswith('C'):
            assert got['sgr'][0]
            assert (got['sgr'][0] == ['\033[0m']) == (original['actual']['sgr'][0] == ['\033[0m'])
        if key.startswith('P'):
            for field in ('calls', 'stderr'):
                if field in small['differences']:
                    assert got[field] == want[field] * 2
        if key.startswith('S'):
            for side in ('actual', 'target'):
                assert small[side]['payload'][0] in original[side]['payload'][0]
    print(f'Verified {len(short)} reductions for {len(divergent)} divergent inputs.')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('folder', type=Path, default=HERE, nargs='?')
    parser.add_argument('--capture', action='store_true')
    args = parser.parse_args()
    verify(args.folder, args.capture)
