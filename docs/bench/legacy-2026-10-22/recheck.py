#!/usr/bin/env python3
"""Mesures de reprise, sans LLM : copies temporaires sous --work uniquement.
Les attendus du banc initial restent inchangés. Commandes exécutées au premier plan.
"""
import argparse
import hashlib
import json
import pathlib
import re
import shutil
import subprocess
import time


def run(command, cwd, output):
    start = time.perf_counter()
    p = subprocess.run(command, cwd=cwd, capture_output=True, text=True, timeout=300)
    elapsed = time.perf_counter() - start
    text = p.stdout + p.stderr
    tee = re.search(r'\[tee:([^\]]+)\]', text)
    if tee:
        text = subprocess.run(['lm-resizer', 'tee', 'read', tee[1]],
                              capture_output=True, text=True, check=True).stdout
    output.write_text(text)
    if p.returncode:
        raise RuntimeError(f'{command}: exit {p.returncode}; see {output}')
    return elapsed, text


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--binary', required=True, type=pathlib.Path)
    ap.add_argument('--corpus', required=True, type=pathlib.Path)
    ap.add_argument('--work', required=True, type=pathlib.Path)
    ap.add_argument('--output', required=True, type=pathlib.Path)
    ap.add_argument('--phase', required=True)
    ap.add_argument('--scale', type=int, default=1)
    ap.add_argument('--mutant', action='store_true')
    ap.add_argument('--single', action='store_true', help='CBACT01C intact, seul')
    args = ap.parse_args()
    binary, corpus, work, output = (p.resolve() for p in
                                    (args.binary, args.corpus, args.work, args.output))
    if work.exists():
        raise SystemExit(f'Refus d’écraser {work}; choisir un dossier temporaire neuf')
    work.mkdir(parents=True)
    output.mkdir(parents=True, exist_ok=True)
    tag = f'{args.phase}-' + ('mutant' if args.mutant else 'single' if args.single else f'x{args.scale}')
    if args.mutant or args.single:
        source = corpus / 'app/cbl/CBACT01C.cbl'
        lines = source.read_text().splitlines(keepends=True)
        assert 'PERFORM 1100-DISPLAY-ACCT-RECORD' in lines[169]
        if args.mutant:
            lines[169] = 'CR0001' + lines[169][6:]
        (work / source.name).write_text(''.join(lines))
    else:
        for n in range(args.scale):
            shutil.copytree(corpus, work / f'copy{n:02}',
                            ignore=shutil.ignore_patterns('.codeexplorer'))
    command = ['lm-resizer', 'exec', '--', str(binary), 'analyze', str(work), '--skip-git']
    elapsed, _ = run(command, work, output / f'{tag}-analyze.txt')
    index = work / '.codeexplorer'
    metrics = json.loads((index / 'metrics.json').read_text())
    result = dict(phase=args.phase, scale=args.scale, mutant=args.mutant, single=args.single,
                  binary_sha256=hashlib.sha256(binary.read_bytes()).hexdigest(),
                  command=command, metrics=metrics, wall_seconds_with_wrapper=elapsed,
                  index_bytes=sum(p.stat().st_size for p in index.rglob('*') if p.is_file()))
    if args.scale == 1:
        queries = {
            'defines': "MATCH (a:Function)-[:DEFINES]->(b:Function) RETURN a.name, a.description, b.name, b.description",
            'calls': "MATCH (a)-[:CALLS]->(b) RETURN a.name, b.name",
            'functions': "MATCH (n:Function) RETURN n.name, n.description, n.livenessStatus, n.isDeadCandidate, n.ambiguousCalls",
        }
        result['queries'] = {}
        for name, query in queries.items():
            cmd = [str(binary), 'cypher', query, '--repo', str(work)]
            _, text = run(cmd, work, output / f'{tag}-{name}.txt')
            rows = json.loads(text[text.index('['):]) if '[' in text else []
            result['queries'][name] = dict(command=cmd, rows=len(rows))
            if name == 'defines':
                result['paragraph_parent_edges'] = sum(
                    str(r['a.description']).startswith('COBOL paragraph') for r in rows)
            if name == 'functions':
                result['unknown_functions'] = sum(r['n.livenessStatus'] == 'unknown' for r in rows)
                result['dead_candidates'] = sum(r['n.isDeadCandidate'] is True for r in rows)
                result['unexpanded_ranges'] = sum(
                    str(note).count('PERFORM range not expanded') for r in rows
                    for note in (r.get('n.ambiguousCalls') or []))
        if metrics['nodes'] > 1:
            run([str(binary), 'context', '1100-DISPLAY-ACCT-RECORD', '--repo', str(work)],
                work, output / f'{tag}-context.txt')
    (output / f'{tag}.json').write_text(json.dumps(result, indent=2, ensure_ascii=False) + '\n')
    print(tag, 'nodes=', metrics['nodes'], 'calls_ms=', next(p['durationMs'] for p in metrics['phases'] if p['name'] == 'calls'), 'wall_s=', round(elapsed, 3), flush=True)
    shutil.rmtree(work)


if __name__ == '__main__':
    main()
