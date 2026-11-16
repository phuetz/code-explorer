#!/usr/bin/env python3
"""Count the exact text read in a callers lookup; never estimates tokens from bytes."""
import argparse
import json
import pathlib
import re
import subprocess

import tiktoken

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('root', type=pathlib.Path, help='ollama at 36a6e994d2f6c4ab94b3555185154d069e5dba87')
parser.add_argument('--binary', default='code-explorer')
parser.add_argument('--output', type=pathlib.Path, required=True, help='outside the source corpus')
args = parser.parse_args()
root, output = args.root.resolve(), args.output.resolve()
output.mkdir(parents=True, exist_ok=True)
binary = str(pathlib.Path(args.binary).resolve()) if '/' in args.binary else args.binary
subprocess.run([binary, 'analyze', '.', '--skip-git'], cwd=root, check=True)
cli = subprocess.check_output([binary, 'context', 'ClientFromEnvironment'], cwd=root)
# Preserve grep's actual path spelling and ordering; that text is part of the baseline.
grep = subprocess.check_output(['grep', '-rn', '--include=*.go', 'ClientFromEnvironment(', '.'], cwd=root)
files = sorted({line.split(':', 1)[0] for line in grep.decode().splitlines()})
source = b''.join((root / name).read_bytes() for name in files)
process = subprocess.Popen([binary, 'mcp'], cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
def rpc(identifier, method, params):
    process.stdin.write(json.dumps({'jsonrpc': '2.0', 'id': identifier, 'method': method, 'params': params}) + '\n')
    process.stdin.flush()
    while line := process.stdout.readline():
        response = json.loads(line)
        if response.get('id') == identifier:
            if 'error' in response:
                raise RuntimeError(response['error'])
            return response['result']
    raise RuntimeError('MCP closed before replying')
try:
    rpc(1, 'initialize', {'protocolVersion': '2024-11-05', 'capabilities': {}, 'clientInfo': {'name': 'bench-callers', 'version': '1'}})
    result = rpc(2, 'tools/call', {'name': 'context', 'arguments': {'name': 'ClientFromEnvironment', 'repo': root.name}})
    if result.get('isError'):
        raise RuntimeError(result)
    mcp = '\n'.join(block['text'] for block in result['content'] if block['type'] == 'text').encode()
finally:
    process.stdin.close()
    try:
        process.wait(timeout=10)
    except subprocess.TimeoutExpired:
        process.terminate()
        process.wait(timeout=10)
# Separate lexical oracle for this pinned Go corpus (not a general Go parser).
call = re.compile(r'\bClientFromEnvironment\s*\(')
function = re.compile(r'^func\s+(?:\([^)]*\)\s*)?([A-Za-z_]\w*)')
callers = set()
sites = 0
for name in files:
    current = None
    for line in (root / name).read_text().splitlines():
        declaration = function.match(line)
        if declaration:
            current = declaration.group(1)
        if call.search(line.split('//', 1)[0]) and not (declaration and current == 'ClientFromEnvironment'):
            sites += 1
            if current:
                callers.add((name.removeprefix('./'), current))
context = json.loads(mcp)
if isinstance(context, list):
    context = context[0]
actual = set()
for edge in context['incoming']:
    if edge['rel'] == 'CALLS':
        file, name = edge['sourceId'].split(':', 1)[1].rsplit(':', 1)
        actual.add((file, name))
assert actual == callers, {'missing': sorted(callers - actual), 'extra': sorted(actual - callers)}
encoding = tiktoken.get_encoding('o200k_base')
results = {'encoding': 'o200k_base', 'files': len(files), 'grep_lines': len(grep.splitlines()), 'tokens': {}, 'oracle': {'call_sites': sites, 'calling_functions': len(callers), 'missing': sorted(callers - actual), 'extra': sorted(actual - callers)}}
for name, data in [('ce-cli', cli), ('ce-mcp', mcp), ('grep', grep), ('files', source)]:
    (output / (name + '.txt')).write_bytes(data)
    results['tokens'][name] = len(encoding.encode(data.decode('utf-8', 'replace'), disallowed_special=()))
(output / 'result.json').write_text(json.dumps(results, indent=2) + '\n')
print(json.dumps(results, indent=2))
