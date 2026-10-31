#!/usr/bin/env python3
"""Rejouer le banc public sans clone, avec HOME isolé et nettoyage des archives.

Les sources proviennent de `git archive` des trois dépôts déjà disponibles.
Les sessions agent sont indépendantes ; aucune connexion ni copie de secret.
Exemple : HOME=/chemin/home python3 scripts/prelaunch-bench.py \
  --sources /chemin/banc/repos/nu --binary target/debug/code-explorer \
  --before /chemin/ancien/code-explorer --graphify /chemin/graphify \
  --output /chemin/preuves --agents --repetitions 3
`--agents` exige une authentification de test préexistante dans ce HOME.
"""
import argparse
import ast
import hashlib
import io
import json
import os
import pwd
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import time

REPO = Path(__file__).resolve().parents[1]
REVISIONS = {'ky': '3541888878', 'flask': 'd086db856b', 'hugo': '87bf5858e6'}
QUESTIONS = [
    ('Q1', 'ky', 'Where is the Retry-After response header read and parsed?'),
    ('Q2', 'ky', 'Who calls getBodySize? List every caller.'),
    ('Q3', 'ky', 'If I change the signature of mergeHeaders, what is impacted? List the upstream callers, transitively.'),
    ('Q4', 'flask', 'Where is an incoming request dispatched to the view function?'),
    ('Q5', 'flask', 'Who calls url_for (the function defined in src/flask/helpers.py)? List the callers.'),
    ('Q6', 'flask', 'If I change Flask.make_response, what is impacted? List the upstream call chain.'),
    ('Q7', 'flask', 'Which classes inherit from Scaffold?'),
    ('Q8', 'hugo', 'Who calls paths.AddLeadingSlash? List every calling function.'),
    ('Q9', 'hugo', 'Where is Markdown converted to HTML?'),
    ('Q10', 'hugo', 'If I change ContentSpec.TrimShortHTML, what is impacted? List the upstream callers, transitively.'),
]
CLI = [
    ['query', 'where is the Retry-After header parsed'], ['context', 'getBodySize'],
    ['impact', 'mergeHeaders', '--direction', 'upstream'],
    ['query', 'where do we dispatch requests to view functions'],
    ['context', 'Function:src/flask/helpers.py:url_for'],
    ['impact', 'Function:src/flask/app.py:make_response', '--direction', 'upstream', '--no-owner-expansion'],
    ['context', 'Scaffold'], ['context', 'AddLeadingSlash'],
    ['query', 'where is markdown converted to HTML'],
    ['impact', 'TrimShortHTML', '--direction', 'upstream', '--no-owner-expansion'],
]
PROMPT = ('You are working in the repository at {cwd}.\n\nQuestion: {question}\n\n'
          'Answer precisely and concisely. Cite file:line for each element of your answer. '
          'Do not modify any file.')


def save(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(data, ensure_ascii=False, indent=2) + '\n')


def environment(home, path):
    env = {k: v for k, v in os.environ.items()
           if not k.startswith(('CLAUDE', 'GIT_')) and k not in ('CODE_EXPLORER_HOME', 'CODEX_HOME')}
    env.update(HOME=str(home), CLAUDE_CONFIG_DIR=str(home / '.claude'),
               PATH=path, GRAPHIFY_BACKEND='none', DISABLE_AUTOUPDATER='1')
    return env


def run(command, cwd, env, log, stdin=None, check=True, timeout=1200):
    start = time.monotonic()
    result = subprocess.run([str(x) for x in command], cwd=cwd, env=env,
                            input=stdin, text=True, capture_output=True, timeout=timeout)
    log.parent.mkdir(parents=True, exist_ok=True)
    log.write_text(result.stdout + '\n' + result.stderr)
    meta = {'command': [str(x) for x in command], 'cwd': str(cwd), 'exit': result.returncode,
            'seconds': round(time.monotonic() - start, 3)}
    save(log.with_suffix('.command.json'), meta)
    if check and result.returncode:
        raise RuntimeError(f'{command}: exit {result.returncode}; voir {log}')
    return result


def archive(source, destination, revision):
    actual = subprocess.check_output(['git', '-C', str(source), 'rev-parse', revision], text=True).strip()
    raw = subprocess.check_output(['git', '-C', str(source), 'archive', actual])
    destination.mkdir(parents=True)
    with tarfile.open(fileobj=io.BytesIO(raw)) as tar:
        tar.extractall(destination, filter='data')
    return {'commit': actual, 'archive_sha256': hashlib.sha256(raw).hexdigest()}


def transcript(raw):
    rows = []
    for line in raw.splitlines():
        try:
            rows.append(json.loads(line))
        except ValueError:
            continue
    result = next((r for r in reversed(rows) if r.get('type') == 'result'), {})
    calls = []
    first = None
    for row in rows:
        if row.get('type') == 'assistant':
            message = row.get('message', {})
            if first is None:
                first = message.get('usage', {})
            calls += [b for b in message.get('content', []) if b.get('type') == 'tool_use']
    return result, calls, first


def agent_command(args, cwd, arm):
    tools = 'Bash,Read,Grep,Glob' + (',Skill' if arm != 'nu' else '')
    # Standard tool allowlist; no --bypassPermissions and no user settings.
    command = [args.claude, '-p', '--model', args.model, '--setting-sources', 'project',
               '--strict-mcp-config', '--no-session-persistence', '--tools', tools,
               '--allowedTools', tools + ',mcp__code-explorer__*',
               '--output-format', 'stream-json', '--verbose', '--max-budget-usd', '3']
    if arm.startswith('ce'):
        command += ['--mcp-config', str(cwd / '.mcp.json')]
    return command


def python_url_for_oracle(root, graph_file):
    """Oracle AST indépendant : sites flask.url_for / from flask import url_for."""
    sites = []
    for path in sorted(root.rglob('*.py')):
        if '.codeexplorer' in path.parts:
            continue
        tree = ast.parse(path.read_text())
        modules, names = set(), set()
        for node in ast.walk(tree):
            if isinstance(node, ast.Import):
                modules.update(alias.asname or alias.name for alias in node.names if alias.name == 'flask')
            if isinstance(node, ast.ImportFrom) and node.module == 'flask':
                names.update(alias.asname or alias.name for alias in node.names if alias.name == 'url_for')
        class Visitor(ast.NodeVisitor):
            def __init__(self):
                self.functions = []
            def visit_FunctionDef(self, node):
                self.functions.append(node.name)
                self.generic_visit(node)
                self.functions.pop()
            visit_AsyncFunctionDef = visit_FunctionDef
            def visit_Call(self, node):
                func = node.func
                if ((isinstance(func, ast.Attribute) and func.attr == 'url_for'
                     and isinstance(func.value, ast.Name) and func.value.id in modules)
                    or (isinstance(func, ast.Name) and func.id in names)):
                    file = path.relative_to(root).as_posix()
                    caller = f'Function:{file}:{self.functions[-1]}' if self.functions else f'File:{file}'
                    sites.append({'file': file, 'line': node.lineno, 'caller': caller})
                self.generic_visit(node)
        Visitor().visit(tree)
    expected = {site['caller'] for site in sites}
    graph = json.loads(graph_file.read_text())
    target = 'Function:src/flask/helpers.py:url_for'
    actual = {r['sourceId'] for r in graph['relationships'].values()
              if r.get('type') == 'CALLS' and r['targetId'] == target}
    return {'sites': sites, 'site_count': len(sites), 'expected_callers': len(expected),
            'returned_callers': len(actual), 'missing': sorted(expected - actual),
            'unexpected': sorted(actual - expected), 'covered': len(expected & actual)}


def engine_comparison(args, root, env, summary):
    """Même sonde et mêmes cinq passes alternées que le banc du 20/10."""
    if not args.probes:
        raise ValueError('--probes requis pour la comparaison moteur graphify')
    measure = args.probes / 'mesure.py'
    gfenv = environment(Path(env['HOME']), f'{args.graphify.parent}:/usr/bin:/bin')
    probe_hashes = {name: hashlib.sha256((args.probes / name).read_bytes()).hexdigest()
                    for name in ['mesure.py', 'liens_go.py', 'liens_pyts.py']}
    save(args.output / 'probe-hashes.json', probe_hashes)
    for name, revision in REVISIONS.items():
        for arm in ['nu', 'gfy']:
            archive(args.sources / name, root / 'repos' / arm / name, revision)
    measurements = []
    for rep in range(1, args.index_passes + 1):
        for name in REVISIONS:
            for arm in ['ce', 'gfy']:
                cwd = root / 'repos' / arm / name
                generated = cwd / ('.codeexplorer' if arm == 'ce' else 'graphify-out')
                if generated.exists():
                    shutil.rmtree(generated)
                commands = [[args.binary, 'analyze', '.', '--skip-git', '--force']] if arm == 'ce' else [
                    [args.graphify, 'extract', '.', '--code-only'], [args.graphify, 'cluster-only', '.']]
                for step, command in enumerate(commands):
                    label = f'{arm}-{name}-r{rep}-{step}'
                    dest = args.output / 'indexing'
                    dest.mkdir(exist_ok=True)
                    run(['/usr/bin/python3', '-I', measure, '--out', dest / f'{label}.json',
                         '--log', dest / f'{label}.log', '--', *command], cwd,
                        env if arm == 'ce' else gfenv, dest / f'{label}-wrapper.log')
                    record = json.loads((dest / f'{label}.json').read_text())
                    record.update(arm=arm, repo=name, repetition=rep, step=step)
                    measurements.append(record)
            print(f'Indexation alternée {name} r{rep} terminée', flush=True)
    save(args.output / 'indexing-summary.json', measurements)
    gfy_cli = [
        ['query', 'where is the Retry-After header parsed'], ['explain', 'getBodySize'],
        ['affected', 'mergeHeaders'], ['query', 'where do we dispatch requests to view functions'],
        ['explain', 'url_for'], ['affected', 'make_response'], ['explain', 'Scaffold'],
        ['affected', 'AddLeadingSlash', '--depth', '1'],
        ['query', 'where is markdown converted to HTML'], ['affected', 'TrimShortHTML'],
    ]
    for (qid, name, _), command in zip(QUESTIONS, gfy_cli):
        run([args.graphify, *command], root / 'repos/gfy' / name, gfenv,
            args.output / 'gfy-cli' / f'{qid}.txt', check=False)
    run(['/usr/bin/python3', '-I', args.probes / 'liens_pyts.py', root], root, env,
        args.output / 'liens-pyts.txt')
    run(['/usr/bin/python3', '-I', args.probes / 'liens_go.py', root / 'repos/nu/hugo',
         root / 'repos/ce/hugo/.codeexplorer/graph.bin', root / 'repos/gfy/hugo/graphify-out/graph.json'],
        root, env, args.output / 'liens-go.txt')
    for name in REVISIONS:
        shutil.copyfile(root / 'repos/gfy' / name / 'graphify-out/graph.json',
                        args.output / f'{name}-graphify-graph.json')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--sources', type=Path, required=True)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--before', type=Path)
    parser.add_argument('--graphify', type=Path)
    parser.add_argument('--output', type=Path, required=True)
    parser.add_argument('--agents', action='store_true')
    parser.add_argument('--probes', type=Path, help='scripts du banc initial (mesure.py, liens_*.py)')
    parser.add_argument('--index-passes', type=int, default=5)
    parser.add_argument('--arms', nargs='+', choices=['nu', 'ce', 'gfy', 'ce-full', 'ce-unprompted'],
                        default=['nu', 'ce', 'gfy'])
    parser.add_argument('--repetitions', type=int, default=3)
    parser.add_argument('--claude', default=os.environ.get('CODE_EXPLORER_CLAUDE', shutil.which('claude') or 'claude'))
    parser.add_argument('--sandbox-root', type=Path,
                        default=os.environ.get('CODE_EXPLORER_BENCH_ROOT'),
                        help='racine autorisée du HOME isolé (défaut : parent du dossier --output)')
    parser.add_argument('--model', default='sonnet')
    args = parser.parse_args()
    if args.repetitions < 1:
        parser.error('au moins une répétition : 10 sessions par bras')
    home = Path(os.environ['HOME']).resolve()
    sandbox = (args.sandbox_root or args.output.resolve().parent).resolve()
    if home == Path(pwd.getpwuid(os.getuid()).pw_dir).resolve() or not home.is_relative_to(sandbox):
        parser.error('HOME isolé sous la racine du banc requis (--sandbox-root)')
    args.output = args.output.resolve()
    args.binary = args.binary.resolve()
    args.before = args.before.resolve() if args.before else None
    args.graphify = args.graphify.absolute() if args.graphify else None
    env = environment(home, f'{args.binary.parent}:/usr/bin:/bin')
    args.output.mkdir(parents=True, exist_ok=True)
    save(args.output / 'protocol.json', {'questions': QUESTIONS, 'repetitions': args.repetitions,
         'arms': args.arms, 'model_requested': args.model, 'agents_requested': args.agents,
         'binary_sha256': hashlib.sha256(args.binary.read_bytes()).hexdigest(),
         'before_sha256': hashlib.sha256(args.before.read_bytes()).hexdigest() if args.before else None,
         'home': str(home), 'permission_mode_difference': 'tool allowlist; no bypassPermissions'})
    # Fail honestly before copying sources if the agent has no authorized test access.
    if args.agents:
        probe = run(agent_command(args, args.output, 'nu'), args.output, env,
                    args.output / 'auth-probe.jsonl', 'Reply with the single word OK.', check=False)
        result, _, _ = transcript(probe.stdout)
        if probe.returncode or result.get('is_error') or not result.get('modelUsage'):
            save(args.output / 'agents-blocked.json', {'reason': result.get('result', 'No model response'),
                 'completed_sessions': 0, 'usage': result.get('usage'), 'exit': probe.returncode})
            raise SystemExit('Banc agent bloqué : aucun accès de test dans le HOME isolé. Voir auth-probe.jsonl')
    summary = {'revisions': {}, 'indexing': {}, 'sessions': []}
    # /dev/shm has no ancestor CLAUDE.md, so project instructions cannot leak
    # from the Code Explorer checkout into the reference arm.
    with tempfile.TemporaryDirectory(prefix='ce-prelaunch-', dir='/dev/shm') as scratch:
        root = Path(scratch)
        arms = args.arms if args.agents else ['ce']
        for arm in arms:
            for name, revision in REVISIONS.items():
                cwd = root / 'repos' / arm / name
                provenance = archive(args.sources / name, cwd, revision)
                summary['revisions'][name] = provenance
                if arm.startswith('ce'):
                    result = run([args.binary, 'analyze', '.', '--skip-git', '--force'], cwd, env,
                                 args.output / arm / f'{name}-analyze.log')
                    meta = json.loads((cwd / '.codeexplorer/meta.json').read_text())
                    summary['indexing'][f'{arm}/{name}'] = meta
                    run([args.binary, 'mcp-install', '--scope', 'project'], cwd, env,
                        args.output / arm / f'{name}-install.log')
                    if arm == 'ce-unprompted':
                        for filename in ['CLAUDE.md', 'AGENTS.md']:
                            (cwd / filename).unlink(missing_ok=True)
                    if arm == 'ce-full':
                        config = json.loads((cwd / '.mcp.json').read_text())
                        config['mcpServers']['code-explorer']['args'].append('--all-tools')
                        save(cwd / '.mcp.json', config)
                    if args.agents:
                        skill = cwd / '.claude/skills/code-explorer/SKILL.md'
                        skill.parent.mkdir(parents=True, exist_ok=True)
                        shutil.copyfile(REPO / '.claude/skills/code-explorer/SKILL.md', skill)
                elif arm == 'gfy':
                    if not args.graphify:
                        parser.error('--graphify requis pour le bras gfy')
                    gfenv = environment(home, f'{args.graphify.parent}:/usr/bin:/bin')
                    for command in [['extract', '.', '--code-only'], ['cluster-only', '.'],
                                    ['install', '--project'], ['claude', 'install']]:
                        run([args.graphify, *command], cwd, gfenv,
                            args.output / arm / f'{name}-{"-".join(command[:2])}.log')
            if not args.agents:
                for (qid, name, _), command in zip(QUESTIONS, CLI):
                    cwd = root / 'repos' / arm / name
                    run([args.binary, *command], cwd, env, args.output / 'cli' / f'{qid}.txt')
                    if args.before:
                        # Same sources, old snapshot rebuilt in a separate archive.
                        before = root / 'before' / name
                        if not before.exists():
                            archive(args.sources / name, before, REVISIONS[name])
                            run([args.before, 'analyze', '.', '--skip-git', '--force'], before, env,
                                args.output / 'before' / f'{name}-analyze.log')
                        run([args.before, *command], before, env, args.output / 'before' / f'{qid}.txt')
                # Raw graph evidence, including the exact helpers.url_for target.
                for name in REVISIONS:
                    shutil.copyfile(root / 'repos/ce' / name / '.codeexplorer/graph.bin',
                                    args.output / f'{name}-graph.json')
                summary['python_url_for'] = python_url_for_oracle(root / 'repos/ce/flask', args.output / 'flask-graph.json')
                for label, binary, flags in [('essential', args.binary, []), ('full', args.binary, ['--all-tools']),
                                              *([('before', args.before, [])] if args.before else [])]:
                    result = run([binary, 'mcp', *flags], root / 'repos/ce/flask', env,
                                 args.output / f'mcp-{label}.jsonl',
                                 '{"jsonrpc":"2.0","id":1,"method":"tools/list"}\n')
                    data = json.loads(result.stdout.splitlines()[0])['result']
                    compact = json.dumps(data, separators=(',', ':'))
                    (args.output / f'mcp-{label}.json').write_text(compact)
                    summary[f'mcp_{label}'] = {'tools': len(data['tools']), 'bytes': len(compact.encode())}
                save(args.output / 'summary.json', summary)
                print(json.dumps({k: v for k, v in summary.items() if k.startswith('mcp_')}))
            else:
                arm_env = environment(home, '/usr/bin:/bin' if arm == 'nu' else
                    f'{args.graphify.parent}:/usr/bin:/bin' if arm == 'gfy' else f'{args.binary.parent}:/usr/bin:/bin')
                for rep in range(1, args.repetitions + 1):
                    for qid, name, question in QUESTIONS:
                        cwd = root / 'repos' / arm / name
                        log = args.output / 'agents' / arm / f'r{rep}' / f'{qid}.jsonl'
                        result = run(agent_command(args, cwd, arm), cwd, arm_env, log,
                                     PROMPT.format(cwd=cwd, question=question), check=False)
                        answer, calls, first = transcript(result.stdout)
                        record = dict(arm=arm, rep=rep, question=qid, exit=result.returncode,
                                      result=answer, tools=calls, first_usage=first)
                        summary['sessions'].append(record)
                        save(args.output / 'agents-summary.json', summary)
                        if result.returncode or answer.get('is_error'):
                            raise RuntimeError(f'Session échouée : {log}')
                        print(f'{arm} r{rep} {qid}: {len(calls)} appels, coût={answer.get("total_cost_usd")}')
        if not args.agents and args.graphify:
            engine_comparison(args, root, env, summary)
    print('Archives QA supprimées ; les preuves sont dans', args.output)


if __name__ == '__main__':
    main()
