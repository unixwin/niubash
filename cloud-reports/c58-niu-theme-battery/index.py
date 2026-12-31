"""Validate the corpus, optionally check a second capture, and print a linkable ledger."""
import argparse
from collections import Counter
from itertools import groupby
import json
from pathlib import Path

from cases import cases
from driver import HERE
from grade import process
from reduce import verify

titles = dict(B='Noninteractive Bash behavior', P='Preview child', S='Prompt switching and expansion',
              E='Failures and recovery', G='Git in external themes', F='Built-in prompt and switches',
              L='Local plugin manager', N='Native Git on Linux', C='NO_COLOR', D='Dumb terminal')


def label(row, meta):
    key = row['case']['ref']
    if key == 'gnu':
        return row['reference']
    version = meta['niu'].split(' —')[0] + ' @ ' + meta['revision'][:8]
    if key == 'render':
        return f"UNCALIBRATED {meta['gnu']} + UNCALIBRATED {version} preview"
    return 'UNCALIBRATED ' + version + ' ' + key.replace('_', ' ')


def entry(row, meta):
    c, comp = row['case'], row['comparison']
    key = c['id']
    actual = comp['actual']
    result = comp['verdict']
    if comp['differences']:
        result += f' [minimum](reduced/R{key}.json) · ' + ', '.join(comp['differences'])
    if 'payload' in actual:
        shown = actual['payload']
    elif 'visible' in actual:
        shown = actual['visible']
    else:
        shown = [actual['stdout'], actual['stderr']]
    observation = json.dumps(shown, ensure_ascii=False).replace('|', r'\|')
    return (f"| [{key}](runs/{key}.json) | {c['name']} | {c['mode']} | "
            f"`{observation}` | {actual['exit']} | {result} | {label(row, meta)} |")


def ledger(rows, meta):
    yield '# C58 case index\n'
    yield ('[Report](../c58-niu-theme-battery.md) · [Build and versions](runs/versions.json)\n')
    yield ('Each ID opens the input, raw bytes, exact reference, expectations and comparison. '
           'A minimum opens a fresh replay of the reduced input. '
           'For cmd, script and stdin the array contains stdout then stderr. '
           'For PTYs it lists idle prompts in order, with a vertical bar before a native right prompt. '
           'See the raw record for editor controls, diagnostics, Git calls and the split replay.\n')
    for group, members in groupby(rows, key=lambda r: r['case']['id'][0]):
        members = list(members)
        tally = Counter(r['comparison']['verdict'] for r in members)
        yield f"## {group} · {titles[group]} · {tally['MATCH']} MATCH · {tally['DIVERGENCE']} DIVERGENCE\n"
        yield '| ID | Case | Mode | Niubash observation | Exit | Verdict | Reference |'
        yield '|---|---|---|---|---:|---|---|'
        for row in members:
            yield entry(row, meta)
        yield ''


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--repeat', type=Path)
    parser.add_argument('--write', action='store_true')
    args = parser.parse_args()
    verify(HERE)
    meta = json.loads((HERE / 'runs/versions.json').read_text())
    rows = process(HERE / 'runs', cases)
    if args.repeat:
        repeat = process(args.repeat, cases)
        for a, b in zip(rows, repeat, strict=True):
            for key in ('verdict', 'differences'):
                assert a['comparison'][key] == b['comparison'][key], a['case']['id']
        print('Same verdicts and failing fields across', len(rows), 'cases.')
    print(Counter(r['comparison']['verdict'] for r in rows))
    print(Counter(c['mode'] for c in cases))
    text = '\n'.join(ledger(rows, meta))
    file = HERE / 'index.md'
    if args.write:
        file.write_text(text)
    else:
        assert file.read_text() == text
