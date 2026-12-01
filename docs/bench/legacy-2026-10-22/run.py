#!/usr/bin/env python3
"""Banc déterministe sans LLM. Exécuter sous HOME isolé, corpus dans _qa/."""
import argparse, hashlib, json, os, pathlib, re, shutil, statistics, subprocess, time
HERE = pathlib.Path(__file__).resolve().parent

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--binary', required=True, type=pathlib.Path)
    ap.add_argument('--root', required=True, type=pathlib.Path)
    ap.add_argument('--output', required=True, type=pathlib.Path)
    ap.add_argument('--phase', required=True)
    args = ap.parse_args()
    binary = args.binary.resolve()
    questions_bytes = (HERE / 'questions.json').read_bytes()
    cases = json.loads(questions_bytes)
    results = {'phase': args.phase, 'binary_sha256': hashlib.sha256(binary.read_bytes()).hexdigest(),
               'questions_sha256': hashlib.sha256(questions_bytes).hexdigest(),
               'home': os.environ['HOME'], 'projects': {}}
    args.output.mkdir(parents=True, exist_ok=True)
    for project in ('carddemo', 'vb6', 'quadpack'):
        root = (args.root / project).resolve()
        measurements = []
        for repetition in range(3):
            index = root / '.codeexplorer'
            if index.exists():
                shutil.rmtree(index)
            command = ['lm-resizer', 'exec', '--', str(binary), 'analyze', str(root), '--skip-git']
            start = time.perf_counter()
            proc = subprocess.run(command, cwd=root, capture_output=True, text=True, timeout=300)
            elapsed = time.perf_counter() - start
            output = proc.stdout + proc.stderr
            tee = re.search(r'\[tee:([^\]]+)\]', output)
            if tee:
                raw = subprocess.run(['lm-resizer', 'tee', 'read', tee[1]], capture_output=True, text=True, check=True)
                output = raw.stdout
            (args.output / f'{args.phase}-{project}-analyze-{repetition+1}.txt').write_text(output)
            metrics = json.loads((index / 'metrics.json').read_text()) if (index / 'metrics.json').exists() else None
            measurements.append({'wall_seconds_with_wrapper': elapsed, 'exit_code': proc.returncode,
                                 'index_bytes': sum(p.stat().st_size for p in index.rglob('*') if p.is_file()),
                                 'graph_bytes': (index / 'graph.bin').stat().st_size if (index / 'graph.bin').exists() else 0,
                                 'metrics': metrics})
            if proc.returncode:
                raise RuntimeError(f'{project} analyze failed: {output}')
        answers = []
        for case in (c for c in cases if c['project'] == project):
            command = [str(binary), *case['command']]
            start = time.perf_counter()
            proc = subprocess.run(command, cwd=root, capture_output=True, text=True, timeout=60)
            elapsed = time.perf_counter() - start
            output = proc.stdout + proc.stderr
            returned = []
            parse_error = None
            if case.get('mode') == 'retrieval-file':
                returned = re.findall(r'\s((?:app/)[^\s:]+):\d+(?:-\d+)?', output)
            elif proc.returncode == 0:
                try:
                    # CLI prints "OK n results" before its JSON array.
                    rows = json.loads(proc.stdout[proc.stdout.index('['):]) if '[' in proc.stdout else []
                    returned = [str(v) for row in rows for v in row.values()]
                except (ValueError, TypeError) as exc:
                    parse_error = str(exc)
            expected, actual = set(case['expected']), set(returned)
            tp, fp, fn = len(expected & actual), len(actual - expected), len(expected - actual)
            answers.append({'id': case['id'], 'question': case['question'], 'command': command,
                            'output': output, 'exit_code': proc.returncode, 'parse_error': parse_error,
                            'seconds': elapsed, 'expected': sorted(expected), 'actual': sorted(actual),
                            'tp': tp, 'fp': fp, 'fn': fn,
                            'recall': tp / len(expected), 'precision': tp / len(actual) if actual else None,
                            'exact': actual == expected and proc.returncode == 0 and parse_error is None})
        tp, fp, fn = (sum(a[k] for a in answers) for k in ('tp', 'fp', 'fn'))
        summary = dict(tp=tp, fp=fp, fn=fn, recall=tp/(tp+fn), precision=tp/(tp+fp) if tp+fp else None,
                       exact=sum(a['exact'] for a in answers), total=len(answers),
                       median_wall_seconds=statistics.median(m['wall_seconds_with_wrapper'] for m in measurements))
        results['projects'][project] = dict(measurements=measurements, answers=answers, summary=summary)
        print(project, json.dumps(summary), flush=True)
        (args.output / f'{args.phase}.json').write_text(json.dumps(results, ensure_ascii=False, indent=2)+'\n')

if __name__ == '__main__':
    main()
