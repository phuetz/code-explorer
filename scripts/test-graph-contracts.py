#!/usr/bin/env python3
"""Replay the missing-feature CLI/MCP contracts on a disposable synthetic repo."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

p=argparse.ArgumentParser(description=__doc__)
p.add_argument('binary', type=Path)
p.add_argument('cases', nargs='+', choices=['009','010','011','012','013','014','015','016'])
a=p.parse_args(); binary=a.binary.resolve()
qa=Path(__file__).resolve().parents[1]/'_qa'; qa.mkdir(exist_ok=True)
with tempfile.TemporaryDirectory(prefix='graph-contracts-',dir=qa) as temp:
    repo=Path(temp)
    def put(path,text):
        f=repo/path; f.parent.mkdir(parents=True,exist_ok=True); f.write_text(text)
    put('source.rs','// TODO: synthetic marker\npub const HEADER_PREFIX: &str = "fixture";\npub fn rust_entry() {}\n')
    put('_qa/copy/source.rs','pub fn quarantine_canary() {}\n')
    put('livereload/livereload.js','export function o() { c(1, true); localJs(); return new Error("fixture"); }\nfunction localJs() {}\n')
    put('common/terminal/colors.go','package terminal\nfunc Error() {}\n')
    put('hugolib/page.go','package hugolib\nfunc c() {}\n')
    put('app.py','class App:\n    def make_response(self):\n        return "ok"\n'+''.join(f'    def caller{i}(self):\n        return self.make_response()\n' for i in range(5))+''.join(f'    def noise{i}(self):\n        return "noise"\n' for i in range(15))+'    def chain(self):\n        return self.caller0()\n')
    put('hub.ts','export function hub() { return 1; }\n'+''.join(f'export function use{i}() {{ return hub(); }}\n' for i in range(15)))
    put('hub.test.ts','import { hub } from "./hub";\nexport function testHub() { return hub(); }\n')
    put('inherit.ts','class Base {}\nclass Middle extends Base {}\nclass Leaf extends Middle {}\n')
    put('film.ts','export function film() { return "buddy film CLI command"; }\n')
    def run(*cmd):
        print('$ code-explorer '+' '.join(cmd),flush=True)
        r=subprocess.run([str(binary),*cmd],cwd=repo,capture_output=True,text=True,timeout=60)
        print(r.stdout,end=''); print(r.stderr,end='')
        if r.returncode: raise AssertionError('CLI exit '+str(r.returncode))
        return r.stdout
    run('analyze','.', '--skip-git')
    failures=[]
    for case in a.cases:
        try:
            if case=='009':
                out=run('context','Function:livereload/livereload.js:o')
                assert 'localJs' in out and 'colors.go' not in out and 'page.go' not in out,out
            elif case=='010':
                out=run('impact','make_response','--direction','upstream','--depth','1')
                assert 'noise' not in out and all('caller'+str(i) in out for i in range(5)),out
                depth2=run('impact','make_response','--direction','upstream','--depth','2')
                assert 'chain' in depth2 and 'chain' not in out,depth2
                expanded=run('impact','make_response','--direction','upstream','--expand-owners')
                assert 'Class App' in expanded and 'Class App' not in out,expanded
            elif case=='011':
                requests=[{'jsonrpc':'2.0','id':1,'method':'initialize','params':{'protocolVersion':'2024-11-05','capabilities':{},'clientInfo':{'name':'synthetic-contract','version':'1'}}}, {'jsonrpc':'2.0','id':2,'method':'tools/call','params':{'name':'search_code','arguments':{'repo':repo.name,'query':'hub'}}}]
                print('$ code-explorer mcp ; initialize + search_code hub',flush=True)
                r=subprocess.run([str(binary),'mcp'],cwd=repo,input=''.join(json.dumps(q)+'\n' for q in requests),capture_output=True,text=True,timeout=30)
                rows=[json.loads(line) for line in r.stdout.splitlines() if line.startswith('{')]
                result=next(row['result'] for row in rows if row.get('id')==2)
                hits=json.loads(result['content'][0]['text']); hit=next(hit for hit in hits if hit['name']=='hub')
                print(json.dumps(hit,indent=2)); assert len(hit['callers'])==5 and hit['callers_total']==16 and hit['callers_truncated'] is True,hit
            elif case=='012':
                out=run('cypher','MATCH (a)-[r:CALLS]->(b) RETURN r.confidence, r.reason LIMIT 5')
                assert 'null' not in out.lower(),out
                def cypher_rows(query):
                    out=run('cypher',query)
                    return json.loads(out[out.index('['):])
                rows=cypher_rows('MATCH (c)-[r:EXTENDS*1..3]->(b) RETURN c.name, b.name, r.confidence, r.reason')
                assert len(rows)==3,rows
                for row in rows:
                    multi=row['c.name']=='Leaf' and row['b.name']=='Base'
                    assert row['r.confidence']==([0.9,0.9] if multi else 0.9),row
                    assert row['r.reason']==(['extends','extends'] if multi else 'extends'),row
                rows=cypher_rows('MATCH (c)-[r:EXTENDS*1..3]->(b) WHERE r.confidence >= 0.5 RETURN c.name, b.name')
                assert {(r['c.name'],r['b.name']) for r in rows}=={('Leaf','Middle'),('Leaf','Base'),('Middle','Base')},rows
                rows=cypher_rows('MATCH (c)-[r:EXTENDS*1..3]->(b) RETURN DISTINCT r.confidence, r.reason ORDER BY r.confidence')
                assert rows==[{'r.confidence':0.9,'r.reason':'extends'},{'r.confidence':[0.9,0.9],'r.reason':['extends','extends']}],rows
            elif case=='013':
                out=run('cypher',"MATCH (n:Function) WHERE n.name = 'quarantine_canary' RETURN n.name")
                assert 'quarantine_canary' not in out,out
            elif case=='014':
                out=run('query','HEADER_PREFIX','--limit','5'); assert 'HEADER_PREFIX' in out,out
                out=run('query','where is the buddy film CLI command defined','--limit','5'); assert 'film.ts' in out,out
            elif case=='015':
                out=run('cypher','MATCH (n:TodoMarker) RETURN n.file, n.line, n.text LIMIT 5')
                assert 'source.rs' in out and 'synthetic marker' in out and 'null' not in out.lower(),out
            elif case=='016':
                out=run('context','Function:hub.ts:hub','--exclude-tests'); assert 'hub.test.ts' not in out and 'use0' in out,out
                out=run('impact','Function:hub.ts:hub','--direction','upstream','--exclude-tests'); assert 'hub.test.ts' not in out and 'use0' in out,out
            print('PASS M-'+case,flush=True)
        except (AssertionError,KeyError,StopIteration) as e:
            failures.append(case); print('FAIL M-'+case+': '+str(e),flush=True)
    raise SystemExit(bool(failures))
