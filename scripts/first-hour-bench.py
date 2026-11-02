#!/usr/bin/env python3
"""Replay the frozen public first-hour bench without cloning or calling an LLM."""
import argparse
import json
import pathlib
import re
import subprocess

ORACLE = pathlib.Path(__file__).resolve().parents[1] / 'tests/first-hour/public-oracle.json'
QUESTIONS = [
    ('Q1', 'ky', 'query', 'where is the Retry-After header parsed'),
    ('Q2', 'ky', 'context', 'getBodySize'),
    ('Q3', 'ky', 'impact', 'mergeHeaders'),
    ('Q4', 'flask', 'query', 'where do we dispatch requests to view functions'),
    ('Q5', 'flask', 'context', 'Function:src/flask/helpers.py:url_for'),
    ('Q6', 'flask', 'impact', 'Function:src/flask/app.py:make_response'),
    ('Q7', 'flask', 'context', 'Scaffold'),
    ('Q8', 'hugo', 'context', 'AddLeadingSlash'),
    ('Q9', 'hugo', 'query', 'where is markdown converted to HTML'),
    ('Q10', 'hugo', 'impact', 'TrimShortHTML'),
]


def run(command, cwd, stdin=None):
    p = subprocess.run(command, cwd=cwd, input=stdin, text=True, capture_output=True, timeout=180)
    if p.returncode:
        raise RuntimeError(f'{command}: exit {p.returncode}\n{p.stdout}\n{p.stderr}')
    return p.stdout, p.stderr


def mcp(binary, repo, requests, flags=()):
    messages = [dict(jsonrpc='2.0', id=i, method=method, params=params)
                for i, (method, params) in enumerate(requests, 1)]
    raw, stderr = run([binary, 'mcp', *flags], repo,
                      ''.join(json.dumps(r) + '\n' for r in messages))
    rows = [json.loads(line) for line in raw.splitlines()]
    assert len(rows) == len(messages), (raw, stderr)
    for row in rows:
        assert 'error' not in row, row
    return rows, messages


def contents(response):
    return json.loads(response['result']['content'][0]['text'])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', required=True, type=pathlib.Path)
    parser.add_argument('--repos-root', required=True, type=pathlib.Path)
    parser.add_argument('--output', required=True, type=pathlib.Path)
    parser.add_argument('--reindex', action='store_true')
    args = parser.parse_args()
    binary = str(args.binary.resolve())
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=True)
    oracle = json.loads(ORACLE.read_text())
    summary = {'oracle_scope': oracle['scope'], 'revisions': {}, 'impacts': {}, 'queries': {}}
    request_count = 0
    for repo, revision in oracle['revisions'].items():
        path = args.repos_root.resolve() / repo
        actual, _ = run(['git', 'rev-parse', 'HEAD'], path)
        assert actual.strip().startswith(revision), f'{repo}: expected {revision}, got {actual}'
        summary['revisions'][repo] = actual.strip()
        if args.reindex:
            stdout, stderr = run([binary, 'analyze', '.', '--force'], path)
            (out / f'{repo}-analyze.txt').write_text(stdout + stderr)

    for case, repo, tool, target in QUESTIONS:
        path = args.repos_root.resolve() / repo
        cli = [binary, tool, target]
        params = {'query' if tool == 'query' else 'target' if tool == 'impact' else 'name': target}
        if tool == 'query':
            params['group_by_process'] = False
        if tool == 'impact':
            cli += ['--direction', 'upstream']
            params['direction'] = 'upstream'
        stdout, stderr = run(cli, path)
        (out / f'{case}-cli.txt').write_text('$ ' + json.dumps(cli) + '\n' + stdout + stderr)
        rows, requests = mcp(binary, path, [('tools/call', {'name': tool, 'arguments': params})])
        request_count += len(requests)
        (out / f'{case}-mcp.json').write_text(json.dumps(rows[0], indent=2) + '\n')
        if tool == 'query':
            summary['queries'][case] = contents(rows[0])

    # CLI/MCP parity and bounded recall/confirmed precision on a fixed oracle.
    for case, data in oracle['cases'].items():
        path = args.repos_root.resolve() / data['repo']
        expected = set(data['expected'])
        summary['impacts'][case] = {}
        for expand in (True, False):
            mode = 'legacy' if expand else 'no-owner'
            cli = [binary, 'impact', data['target'], '--direction', 'upstream']
            cli += ['--expand-owners'] if expand else ['--no-owner-expansion']
            stdout, stderr = run(cli, path)
            (out / f'{case}-{mode}-cli.txt').write_text('$ ' + json.dumps(cli) + '\n' + stdout + stderr)
            params = {'target': data['target'], 'direction': 'upstream', 'expand_owners': expand}
            rows, requests = mcp(binary, path, [('tools/call', {'name': 'impact', 'arguments': params})])
            request_count += len(requests)
            (out / f'{case}-{mode}-mcp.json').write_text(json.dumps(rows[0], indent=2) + '\n')
            nodes = contents(rows[0])[0]['callers']
            ids = {n['id'] for n in nodes}
            total = re.search(r'Total potentially impacted: (\d+) symbols', stdout)
            assert total and int(total[1]) == len(ids), (case, mode, stdout)
            assert all(f"{n['name']} ({n['filePath']}" in stdout for n in nodes)
            hits = ids & expected
            metrics = {
                'returned': len(ids), 'confirmed': len(hits), 'oracle_size': len(expected),
                'recall_on_witnesses': len(hits) / len(expected),
                'confirmed_precision_lower_bound': len(hits) / len(ids) if ids else None,
                'missing_witnesses': sorted(expected - ids),
                'outside_oracle': sorted(ids - expected),
            }
            summary['impacts'][case][mode] = metrics
            print(case, mode, f"{len(hits)}/{len(expected)} witnesses, {len(ids)} returned")

    # Default repo is exercised above: no tool call supplies a repo argument.
    for enabled in (False, True):
        rows, requests = mcp(binary, args.repos_root / 'flask', [('tools/list', {})],
                             ['--sfd-tools'] if enabled else [])
        request_count += len(requests)
        names = {t['name'] for t in rows[0]['result']['tools']}
        assert len(names) == (10 if enabled else 7)
        assert ('write_sfd_draft' in names) == enabled
        (out / ('sfd-catalogue.json' if enabled else 'base-catalogue.json')).write_text(
            json.dumps(rows[0], indent=2) + '\n')
    for label, target in [('go-New', 'Function:tpl/transform/transform.go:New'),
                          ('go-Highlight', 'Method:tpl/transform/transform.go:Highlight')]:
        stdout, stderr = run([binary, 'context', target], args.repos_root / 'hugo')
        (out / f'{label}.txt').write_text(stdout + stderr)
        if label == 'go-New':
            callers = stdout.split('Callers (')[1].split('Callees (')[0]
            assert 'Function init' in callers
            assert all(f'Method {name} [' not in callers for name in ['Highlight', 'ToMath', 'HTMLToMarkdown'])
        else:
            assert not re.search(r'-> Method Highlight \[confidence 1\.00', stdout)

    summary['mcp_requests'] = request_count
    (out / 'summary.json').write_text(json.dumps(summary, indent=2) + '\n')
    (out / 'oracle.json').write_text(ORACLE.read_text())
    print(f'CLI/MCP replay OK; {request_count} MCP requests; details in {out}')


if __name__ == '__main__':
    main()
