#!/usr/bin/env python3
"""ExportRegressions black-box regressions. Requires a built CLI, Node/Playwright and Poppler.

Run: python3 scripts/test-export-regressions.py --cli /absolute/path/code-explorer
The local HTTP oracle never contacts a model provider. --live runs a real,
small enrichment through config test, using the caller's existing config.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import shutil
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ROOT = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument('--cli', required=True)
parser.add_argument('--live', action='store_true')
args, unittest_args = parser.parse_known_args()
CLI = str(Path(args.cli).resolve())


class ExportRegressions(unittest.TestCase):
    def setUp(self):
        (ROOT / '_qa').mkdir(exist_ok=True)
        self.tmp = tempfile.TemporaryDirectory(prefix='ce-export-', dir=ROOT / '_qa')
        self.root = Path(self.tmp.name)
        self.env = dict(os.environ, USERPROFILE=str(self.root),
                        CODE_EXPLORER_HOME=str(self.root / 'registry'), NO_COLOR='1')
        for key in ('ANTHROPIC_API_KEY', 'OPENAI_API_KEY', 'CODE_EXPLORER_API_KEY'):
            self.env.pop(key, None)

    def tearDown(self):
        self.tmp.cleanup()

    def run_cli(self, *argv):
        result = subprocess.run([CLI, *argv], env=self.env, text=True,
                                capture_output=True, timeout=150)
        print(f'COMMAND {argv}: exit={result.returncode}\n{result.stdout}{result.stderr}')
        return result

    def test_B1_pdf_real_render(self):
        md = self.root / 'diagrams.md'
        md.write_text('# Rendu ExportRegressions\n\n```mermaid\nflowchart TD\n A[Analyse] --> B[Documentation]\n```\n\n'
                      '```mermaid\nsequenceDiagram\n Client->>Moteur: Générer\n Moteur-->>Client: PDF\n```\n')
        result = self.run_cli('generate', 'pdf', '--input', str(md))
        self.assertEqual(result.returncode, 0)
        text = subprocess.check_output(['pdftotext', str(md.with_suffix('.pdf')), '-'], text=True)
        self.assertNotIn('flowchart TD', text, 'raw Mermaid was printed instead of a diagram')
        self.assertNotIn('sequenceDiagram', text)
        self.assertIn('Mermaid: 2/2 diagrams rendered', result.stdout)
        self.assertIn('Documentation', text)

    def test_B2_config_exercises_enrichment(self):
        requests = []
        state = {'empty': False}
        class Oracle(BaseHTTPRequestHandler):
            def log_message(self, *unused):
                pass
            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
                requests.append(body)
                payload = {'lead': 'Hello. Test local de documentation enrichie.',
                           'section_augments': [], 'related_pages': [],
                           'relevant_source_ids': [], 'closing_summary': ''}
                if state['empty']:
                    payload = {}
                reply = {'choices': [{'message': {'content': json.dumps(payload)},
                                      'finish_reason': 'stop'}]}
                data = json.dumps(reply).encode()
                self.send_response(200)
                self.send_header('Content-Type', 'application/json')
                self.send_header('Content-Length', str(len(data)))
                self.end_headers()
                self.wfile.write(data)
        server = ThreadingHTTPServer(('127.0.0.1', 0), Oracle)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            conf = self.root / '.codeexplorer/chat-config.json'
            conf.parent.mkdir()
            conf.write_text(json.dumps({'provider': 'anthropic', 'model': 'claude-haiku-5-5',
                'base_url': f'http://127.0.0.1:{server.server_port}/v1',
                'api_key': 'FAKE-KEY-ExportRegressions', 'max_tokens': 8192}))
            result = self.run_cli('config', 'test')
            self.assertEqual(result.returncode, 0)
            self.assertEqual(len(requests), 1)
            body = requests[0]
            self.assertIn('GNX:LEAD', json.dumps(body), 'config test only sent a greeting')
            self.assertLessEqual(body['max_tokens'], 64000)
            self.assertNotIn('response_format', body, 'Claude compatibility does not promise JSON mode')
            self.assertNotIn('temperature', body)
            self.assertIn('Enrichment successful', result.stdout)
            state['empty'] = True
            rejected = self.run_cli('config', 'test')
            self.assertNotEqual(rejected.returncode, 0, 'a 200 without applied prose must fail')
            self.assertIn('Enrichment failed', rejected.stdout)
        finally:
            server.shutdown()
            server.server_close()
            thread.join()

    def test_B3_sidecar_is_declared(self):
        conf = json.loads((ROOT / 'crates/code-explorer-desktop/tauri.conf.json').read_text())
        self.assertIn('binaries/code-explorer', conf['bundle'].get('externalBin', []))

    def test_B7_json_and_text_block_red(self):
        docs = self.root / 'docs'
        docs.mkdir()
        (docs / 'overview.md').write_text('# Vue\n\nTODO à compléter\n<!-- GNX:LEAD -->\n[Absent](missing.md)\n')
        for mode in ([], ['--json']):
            with self.subTest(mode=mode):
                result = self.run_cli('validate-docs', '--docs-dir', str(docs), *mode)
                self.assertEqual(result.returncode, 2)
                report = json.loads((docs / '_meta/validation.json').read_text())
                self.assertGreater(report['red_count'], 0)

    def test_B10_authors_opt_in(self):
        repo = self.root / 'project'
        fixture = os.environ.get('ExportRegressions_DOTNET_FIXTURE')
        if fixture:
            shutil.copytree(fixture, repo,
                            ignore=shutil.ignore_patterns('.git', '.codeexplorer', 'bin', 'obj'))
        else:
            repo.mkdir()
            (repo / 'names.py').write_text(
                'def normalize_name(name):\n    return name.strip().lower()\n',
                encoding='utf-8')
            (repo / 'shop.py').write_text(
                'from names import normalize_name\n\ndef find_product(name):\n'
                '    return normalize_name(name)\n',
                encoding='utf-8')
        for cmd in (['init', '-q'],
                    *(['add', str(path.relative_to(repo))]
                      for path in sorted(repo.rglob('*')) if path.is_file()),
                    ['-c', 'user.name=ExportRegressions PRIVATE AUTHOR', '-c', 'user.email=j1@example.invalid', 'commit', '-qm', 'fixture']):
            subprocess.run(['git', '-C', str(repo), *cmd], check=True, capture_output=True)
        self.assertEqual(self.run_cli('analyze', str(repo)).returncode, 0)
        for flags, include in (([], False), (['--include-authors'], True)):
            result = self.run_cli('generate', 'docs', '--path', str(repo), *flags)
            self.assertEqual(result.returncode, 0)
            docs = repo / '.codeexplorer/docs'
            all_text = '\n'.join(p.read_text() for p in docs.rglob('*.md'))
            self.assertEqual('ExportRegressions PRIVATE AUTHOR' in all_text, include)
            index = (docs / '_index.json').read_text()
            self.assertEqual('ownership.md' in index, include)


if __name__ == '__main__':
    if args.live:
        if not os.environ.get('ANTHROPIC_API_KEY'):
            raise SystemExit('NOT RUN: ANTHROPIC_API_KEY is absent. Configure Anthropic, then rerun with --live.')
        (ROOT / "_qa").mkdir(exist_ok=True)
        # Keep the key in the environment, with an isolated key-free config.
        with tempfile.TemporaryDirectory(prefix='ce-export-live-', dir=ROOT / '_qa') as live:
            conf = Path(live) / '.codeexplorer/chat-config.json'
            conf.parent.mkdir()
            conf.write_text(json.dumps({'provider': 'anthropic',
                'base_url': 'https://api.anthropic.com/v1',
                'model': os.environ.get('ExportRegressions_ANTHROPIC_MODEL', 'claude-haiku-5-5'),
                'max_tokens': 8192}))
            env = dict(os.environ, USERPROFILE=live)
            raise SystemExit(subprocess.call([CLI, 'config', 'test'], env=env))
    unittest.main(argv=[__file__, *unittest_args], verbosity=2)
