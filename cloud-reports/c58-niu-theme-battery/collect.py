"""Capture raw runs in a directory. Pass case IDs after the output path to subset."""
from concurrent.futures import ProcessPoolExecutor, as_completed
from hashlib import sha256
import json
from pathlib import Path
import platform
import subprocess as sp
import sys

from cases import cases
from driver import BASH, GIT, HERE, NIU, ROOT, observe

DOCS = {
    'floor': 'docs/src/configuration.md:3-74, docs/src/advanced-usage.md:322-345, '
             'config_resolve.rs:77-174, prompt_segments.rs:37-111,146-185,340-395, prompt_segments_render.rs:1-89 and prompt_segments_content.rs:16-158',
    'native_git': 'config_resolve.rs:97-101, prompt_segments_content.rs:271-289 (non-Windows), docs/src/configuration.md:50-74',
    'legacy': 'skills/niubash/references/prompt-plugins.md:9-22',
    'plugins': 'docs/src/plugins.md:29-57, docs/src/advanced-usage.md:322-345, docs/src/hooks.md:19-31',
    'preview': 'plugins/theme_preview.rs:1-29,49-61, shell.rs:3470-3502, src/main.rs:1061-1091',
    'wrapper': 'CHANGELOG.md:125 (#1125), prompt.rs:135-151',
    'no_color': 'docs/audit/adversarial-matrix.md:235-262 AM05 (zero SGR), docs/src/configuration.md:50-74'
}


def command(*args):
    return sp.check_output(args, cwd=ROOT, text=True).strip()


def versions():
    def digest(p):
        with p.open('rb') as f:
            from hashlib import file_digest
            return file_digest(f, sha256).hexdigest()
    return dict(lock_blob=command('git', 'rev-parse', 'HEAD:Cargo.lock'),
                revision=command('git', 'log', '-1', '--format=%H', '--', '.', ':(exclude)cloud-reports'),
                rubash=command('git', '-C', '../rubash', 'rev-parse', 'HEAD'),
                niu=command(NIU, '--version'), niu_sha256=digest(NIU),
                gnu=command(BASH, '--version').splitlines()[0], bash_sha256=digest(BASH),
                git=command(GIT, '--version'), kernel=platform.release(),
                platform=platform.machine(), python=platform.python_version(),
                cargo=command('cargo', '--version'), rustc=command('rustc', '--version'))


def reference(c, meta):
    name = c['ref']
    if name == 'gnu':
        return 'UNCALIBRATED ' + meta['gnu']
    if name == 'render':
        return 'UNCALIBRATED ' + meta['gnu'] + ' (one @P) + ' + reference({'ref': 'preview'}, meta)
    return ('UNCALIBRATED ' + meta['niu'].split(' —')[0] + ' @ ' +
            meta['revision'] + ' ' + DOCS[name])


def capture(c, meta):
    result = dict(case=c, reference=reference(c, meta), niu=observe(c, NIU))
    if c['ref'] == 'gnu':
        result['gnu'] = observe(c, BASH)
    elif c['ref'] == 'render':
        # Borrow only the marker envelope. GNU expands the same PS1 once.
        code = c['code'] + r"""; printf '__NIU_PS1_BEGIN__\n%s\n__NIU_PS1_END__\n' "${PS1@P}" """
        result['gnu'] = observe(dict(c, env={}, code=code), BASH)
    return result


def save(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + '\n')


def collect(out, selected):
    out.mkdir(exist_ok=True, parents=True)
    meta = versions()
    if (out / 'versions.json').exists():
        assert json.loads((out / 'versions.json').read_text()) == meta
    save(out / 'versions.json', meta)
    failures = []
    with ProcessPoolExecutor(max_workers=3) as pool:
        futures = {pool.submit(capture, c, meta): c['id'] for c in selected}
        for task in as_completed(futures):
            name = futures[task]
            try:
                result = task.result()
                save(out / (name + '.json'), result)
                print(name, flush=True)
            except Exception as exc:
                failures.append(name)
                print(name, repr(exc), file=sys.stderr, flush=True)
    if failures:
        sys.exit(f'Failed captures: {failures}')


if __name__ == '__main__':
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE / 'runs'
    ids = sys.argv[2:]
    selected = [c for c in cases if not ids or c['id'] in ids]
    assert not ids or len(selected) == len(set(ids))
    collect(out, selected)
