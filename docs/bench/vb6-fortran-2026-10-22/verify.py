#!/usr/bin/env python3
"""Audits complémentaires : ensembles complets d'appels, vrai F77, charge.
Exécuter sous HOME isolé. Corpus et fichiers temporaires exclusivement dans _qa.
"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tempfile
import urllib.request

HERE = Path(__file__).resolve().parent

def run(binary, root, command, output, label, compressed=False):
    argv = [str(binary), *command]
    p = subprocess.run(['lm-resizer', 'exec', '--', *argv] if compressed else argv,
                       cwd=root, capture_output=True, text=True, timeout=300)
    text = p.stdout + p.stderr
    tee = re.search(r'\[tee:([^\]]+)\]', text)
    if tee:
        text = subprocess.check_output(['lm-resizer', 'tee', 'read', tee[1]], text=True)
    (output / (label + '.txt')).write_text(text)
    if p.returncode:
        raise RuntimeError(text)
    return text, argv

def query(binary, root, cypher, output, label):
    text, cmd = run(binary, root, ['cypher', cypher], output, label)
    rows = json.loads(text[text.index('['):]) if '[' in text else []
    return rows, cmd

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--binary', type=Path, required=True)
    ap.add_argument('--corpora', type=Path, required=True)
    ap.add_argument('--work', type=Path, required=True)
    ap.add_argument('--output', type=Path, required=True)
    ap.add_argument('--scale', action='store_true')
    args = ap.parse_args()
    binary, work, output = args.binary.resolve(), args.work.resolve(), args.output.resolve()
    if '_qa' not in work.parts and not str(work).startswith('/dev/shm/'):
        raise ValueError('Le travail temporaire doit rester sous _qa ou /dev/shm')
    work.mkdir(parents=True, exist_ok=True)
    output.mkdir(parents=True, exist_ok=True)
    result = {'binary_sha256': hashlib.sha256(binary.read_bytes()).hexdigest(), 'audits': [], 'scales': []}
    with tempfile.TemporaryDirectory(prefix='f77-', dir=work) as tmp:
        lapack = Path(tmp)
        manifest = json.loads((HERE / 'lapack.json').read_text())
        for entry in manifest['files']:
            url = f"https://raw.githubusercontent.com/{manifest['repository']}/{manifest['commit']}/{entry['file']}"
            data = urllib.request.urlopen(url, timeout=60).read()
            assert hashlib.sha256(data).hexdigest() == entry['sha256'], url
            p = lapack / entry['file']; p.parent.mkdir(parents=True, exist_ok=True); p.write_bytes(data)
        run(binary, lapack, ['analyze', '.', '--skip-git'], output, 'lapack-analyze', True)
        vb = args.corpora.resolve() / 'vb6'
        ft = args.corpora.resolve() / 'quadpack'
        audits = [
            (vb, 'Modules/Files.bas', 'FileCopyW', [('InitializeFSO','Modules/Files.bas'),('FileCopyW','Classes/pdFSO.cls')]),
            (vb, 'Modules/Files.bas', 'RequestTempFile', [('UniqueTempFilename','Modules/OS.bas')]),
            (vb, 'Modules/Files.bas', 'FileDeleteIfExists', [('InitializeFSO','Modules/Files.bas'),('FileExists','Classes/pdFSO.cls'),('FileDelete','Classes/pdFSO.cls')]),
            (vb, 'Classes/pdStringStack.cls', 'GetNumOfStrings', []),
            (ft, 'src/quadpack_generic.F90', 'dqag', [('dqage','src/quadpack_generic.F90'),('xerror','src/quadpack_generic.F90')]),
            (ft, 'src/quadpack_generic.F90', 'dqk21', []),
            (lapack, 'BLAS/SRC/dgemm.f', 'DGEMM', [('LSAME','BLAS/SRC/lsame.f'),('XERBLA','BLAS/SRC/xerbla.f')]),
            (lapack, 'BLAS/SRC/dgemv.f', 'DGEMV', [('LSAME','BLAS/SRC/lsame.f'),('XERBLA','BLAS/SRC/xerbla.f')]),
        ]
        for i, (root, file, name, expected) in enumerate(audits):
            cypher = f"MATCH (a)-[:CALLS]->(b) WHERE a.filePath = '{file}' AND a.name = '{name}' RETURN DISTINCT b.name, b.filePath"
            rows, cmd = query(binary, root, cypher, output, f'audit-{i+1}')
            actual = {(r['b.name'], r['b.filePath']) for r in rows}
            expected = set(expected)
            result['audits'].append(dict(symbol=name, file=file, command=cmd,
                expected=sorted(expected), actual=sorted(actual), tp=len(actual & expected),
                fp=len(actual-expected), fn=len(expected-actual), exact=actual == expected))
        (output / 'verification.json').write_text(json.dumps(result, indent=2)+'\n')
    if args.scale:
        for language in ['vb6', 'fortran']:
            for ambiguous in [False, True]:
                for size in [200, 1000, 2000]:
                    with tempfile.TemporaryDirectory(prefix='scale-', dir=work) as tmp:
                        root = Path(tmp)
                        for i in range(size):
                            name = 'work' if ambiguous else f'work{i}'
                            if language == 'vb6':
                                content = f'Attribute VB_Name = "M{i}"\nSub Driver{i}()\nCall {name}\nEnd Sub\n'
                                target = f'Attribute VB_Name = "T{i}"\nPublic Sub {name}()\nEnd Sub\n'
                                ext = 'bas'
                            else:
                                content = f'subroutine driver{i}()\ncall {name}()\nend subroutine\n'
                                target = f'subroutine {name}()\nend subroutine\n'
                                ext = 'f90'
                            (root / f'caller{i}.{ext}').write_text(content)
                            (root / f'target{i}.{ext}').write_text(target)
                        label = f'scale-{language}-{ambiguous}-{size}'
                        _, cmd = run(binary, root, ['analyze', '.', '--skip-git'], output, label, True)
                        metrics = json.loads((root/'.codeexplorer/metrics.json').read_text())
                        rows, _ = query(binary, root, 'MATCH (a)-[:CALLS]->(b) RETURN count(*)', output, label+'-count')
                        count = next(iter(rows[0].values()))
                        assert count == (0 if ambiguous else size), (label,count)
                        result['scales'].append(dict(language=language, ambiguous=ambiguous, pairs=size,
                            calls=count, metrics=metrics, command=cmd))
                        (output/'verification.json').write_text(json.dumps(result,indent=2)+'\n')
                        print(label, {p['name']:p['durationMs'] for p in metrics['phases'] if p['name'] in ('calls','imports')},flush=True)
    print('Audits:', result['audits'])

if __name__ == '__main__':
    main()
