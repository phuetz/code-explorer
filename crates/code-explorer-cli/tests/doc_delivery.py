#!/usr/bin/env python3
"""Black-box regressions: python doc_delivery.py /path/to/code-explorer.
No external AI calls. Requires installed local Node/Playwright/Chromium.
Set NODE_PATH and PLAYWRIGHT_BROWSERS_PATH for those installations if needed.
TMPDIR defaults to cwd/_qa/doc-delivery. Bubblewrap or unshare cut the network when available. Otherwise the production offline browser context
and local deny proxy are exercised, with no claim of OS network-namespace isolation.
"""
import zipfile, contextlib, hashlib, http.server, json, os, pathlib, subprocess, sys, tempfile, threading, unittest
import xml.etree.ElementTree as ET
BINARY = str(pathlib.Path(sys.argv.pop(1)).resolve())

class Delivery(unittest.TestCase):
    def setUp(self):
        pathlib.Path(os.environ.get('TMPDIR', str(pathlib.Path.cwd()/'_qa'/'doc-delivery'))).mkdir(parents=True, exist_ok=True)
        self.tmp = tempfile.TemporaryDirectory(prefix='ce-delivery-', dir=os.environ.get('TMPDIR', str(pathlib.Path.cwd()/'_qa'/'doc-delivery')))
        self.root = pathlib.Path(self.tmp.name)
        self.repo = self.root/'python-library'
        self.repo.mkdir()
        (self.repo/'pyproject.toml').write_text('[project]\nname = "tiny-library"\nrequires-python = ">=3.11"\n', encoding='utf8')
        (self.repo/'model.py').write_text('class Thing:\n    def __init__(self, value):\n        self.value = value\n    def double(self):\n        return self.value * 2\n', encoding='utf8')
        (self.repo/'main.py').write_text('from model import Thing\ndef run(value):\n    return Thing(value).double()\ndef format_value(value):\n    return str(run(value))\n', encoding='utf8')
        self.env = {k:v for k,v in os.environ.items() if not k.endswith('_API_KEY')}
        self.env['TMPDIR'] = str(self.root/'tmp')
        pathlib.Path(self.env['TMPDIR']).mkdir()
        self.home_tmp = tempfile.TemporaryDirectory(prefix='ce-delivery-home-', dir=os.environ.get('HOME', str(self.root)))
        self.env['HOME'] = self.home_tmp.name
        self.env['CODE_EXPLORER_HOME'] = str(self.root/'registry')
        self.env['SOURCE_DATE_EPOCH'] = '1791468000'
        self.env.pop('CODE_EXPLORER_MERMAID_PLACEHOLDER',None)
        pathlib.Path(self.env['HOME']).mkdir(exist_ok=True)
        result=self.run_ce('analyze',str(self.repo),'--skip-git')
        self.assertEqual(result.returncode,0,result.stderr)

    def tearDown(self):
        self.tmp.cleanup()
        self.home_tmp.cleanup()
    def run_ce(self,*args, offline=False):
        cmd = [BINARY]+list(args)
        if offline:
            bwrap=__import__('shutil').which('bwrap')
            unshare=__import__('shutil').which('unshare')
            cut=[bwrap,'--dev-bind','/','/','--unshare-net','--'] if bwrap else None
            if cut and subprocess.run([*cut,'true'],capture_output=True).returncode == 0:
                cmd=cut+cmd
            elif unshare and subprocess.run([unshare,'-rn','true'],capture_output=True).returncode == 0:
                cmd=[unshare,'-rn']+cmd
            else:
                print('OS network namespace unavailable; testing offline context + local deny proxy', flush=True)

        return subprocess.run(cmd, env=self.env, text=True, capture_output=True, timeout=150)

    @contextlib.contextmanager
    def provider(self, code=200, payload=None, provider='ollama'):
        received=[]
        content=json.dumps(payload or {'lead':'Texte effectivement produit par le fournisseur de test.','section_augments':[],'related_pages':[]}).encode()
        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self,*args): pass
            def do_POST(self):
                received.append(json.loads(self.rfile.read(int(self.headers.get('Content-Length','0')))))
                self.send_response(code); self.send_header('Content-Type','application/json');self.end_headers()
                self.wfile.write(json.dumps({'choices':[{'message':{'content':content.decode()}}], 'usage':{'prompt_tokens':100,'completion_tokens':20}}).encode() if code==200 else b'{"error":{"message":"PRIVATE_PROVIDER_TRACE_DO_NOT_DISPLAY"}}')
        server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler)
        thread=threading.Thread(target=server.serve_forever,daemon=True);thread.start()
        config={'provider':provider,'model':'test-local','base_url':f'http://127.0.0.1:{server.server_port}/v1','api_key':'','max_tokens':256,'enrichment':{'monolithic_max_tokens_floor':256,'profiles':{'fast':{'max_retries':0,'min_gap_ms':0}}}}
        dest=pathlib.Path(self.env['HOME'])/'.codeexplorer';dest.mkdir(exist_ok=True)
        (dest/'chat-config.json').write_text(json.dumps(config))
        try: yield received
        finally: server.shutdown();server.server_close();thread.join()

    def page(self,name,anchors=False):
        out=self.root/name;out.mkdir()
        (out/'overview.md').write_text('# Documentation\n'+('<!-- GNX:LEAD -->\n' if anchors else '')+'\nUn texte de référence suffisamment détaillé pour déclencher un enrichissement. Les chemins et les preuves restent dans le projet de test.\n')
        (out/'_index.json').write_text(json.dumps({'project':{'name':'test'},'pages':[{'id':'overview','title':'Documentation','path':'overview.md'}]}))
        return out
    def enrich(self,out,*flags):
        return self.run_ce('generate','html','--path',str(self.repo),'--output-dir',str(out),'--enrich-only','--enrich','--enrich-profile','fast',*flags)

    def test_validation_json_has_same_failure_code(self):
        out=self.page('lint');(out/'overview.md').write_text('# Page\nTODO\n<!-- GNX:LEAD -->\n[Absent](missing.md)\n')
        plain=self.run_ce('validate-docs','--docs-dir',str(out));machine=self.run_ce('validate-docs','--docs-dir',str(out),'--json')
        self.assertEqual(plain.returncode,2);self.assertEqual(machine.returncode,2)
        self.assertEqual(json.loads(machine.stdout)['red_count'],3)

    def test_external_ai_requires_explicit_choice(self):
        with self.provider(401,provider='openai') as requests:
            r=self.enrich(self.page('consent'))
            self.assertNotEqual(r.returncode,0)
            self.assertEqual(len(requests),0,'Source sent before explicit opt-in')
            self.assertIn('--allow-external-ai',r.stderr)

    def test_provider_failure_clear_and_json_status_identical(self):
        with self.provider(401) as requests:
            plain=self.enrich(self.page('error-plain'))
            machine=self.enrich(self.page('error-json'),'--json')
            self.assertEqual(plain.returncode,1);self.assertEqual(machine.returncode,plain.returncode)
            self.assertIn('Authentification refusée',plain.stderr)
            self.assertNotIn('PRIVATE_PROVIDER_TRACE',plain.stdout+plain.stderr+machine.stdout+machine.stderr)
            self.assertEqual(json.loads(machine.stdout)['status'],'failed')
            self.assertEqual(len(requests),2,'Provider failures must stop after one request per run')

    def test_budget_stops_before_request(self):
        with self.provider() as requests:
            r=self.enrich(self.page('budget'),'--enrich-token-budget','0')
            self.assertNotEqual(r.returncode,0);self.assertEqual(len(requests),0)
            self.assertIn('Plafond',r.stderr)

    def test_applied_and_no_changes_are_distinct(self):
        with self.provider() as requests:
            no=self.page('no-change');yes=self.page('applied',True)
            r=self.enrich(no);self.assertEqual(r.returncode,0,r.stderr)
            status=json.loads((no/'_meta/enrichment.json').read_text());self.assertEqual(status['status'],'no_changes');self.assertEqual(status['pages_modified'],0)
            r=self.enrich(yes);self.assertEqual(r.returncode,0,r.stderr)
            status=json.loads((yes/'_meta/enrichment.json').read_text());self.assertEqual(status['status'],'applied');self.assertEqual(status['pages_modified'],1)
            self.assertEqual(len(requests),2)

    def test_stack_comes_from_manifest_and_not_entity_label(self):
        out=self.root/'docs'
        r=self.run_ce('generate','docs','--path',str(self.repo),'-o',str(out),offline=True)
        self.assertEqual(r.returncode,0,r.stderr)
        text='\n'.join(p.read_text() for p in out.rglob('*.md'))
        for assertion in ['.NET Framework 4.8','SQL Server 2012','IIS Express','Entity Framework 6','ASP.NET MVC 5','Web.config']:
            self.assertTrue(assertion not in text,f'Invented stack: {assertion}')
        self.assertIn('requires-python',text);self.assertIn('pyproject.toml:L3',text)

    def test_controller_does_not_prove_framework_or_business_flow(self):
        repo=self.root/'controller-library';repo.mkdir()
        (repo/'CustomerController.cs').write_text('namespace Tiny { public class Controller {} public class CustomerController : Controller { public string Index() { return "ok"; } public string Create() { return "ok"; } } }')
        r=self.run_ce('analyze',str(repo),'--skip-git');self.assertEqual(r.returncode,0,r.stderr)
        out=self.root/'controller-docs'
        r=self.run_ce('generate','docs','--path',str(repo),'-o',str(out),offline=True);self.assertEqual(r.returncode,0,r.stderr)
        text='\n'.join(p.read_text() for p in out.rglob('*.md'))
        for assertion in ['ASP.NET MVC 5','.NET Framework','Visual Studio','IIS Express','SQL Server','Entity Framework','Telerik','CustomerLookup','EXTLEDGER','HTTP Basic']:
            self.assertTrue(assertion not in text,f'Controller label invented facts: {assertion}')

    def test_python_test_inventory_is_not_runtime_coverage(self):
        (self.repo/'test_math.py').write_text('def test_double():\n    assert 2 * 2 == 4\n')
        r=self.run_ce('analyze',str(self.repo),'--skip-git','--force');self.assertEqual(r.returncode,0,r.stderr)
        out=self.root/'health'
        r=self.run_ce('generate','docs','--path',str(self.repo),'-o',str(out),offline=True);self.assertEqual(r.returncode,0,r.stderr)
        text=(out/'project-health.md').read_text()
        self.assertTrue('| Tests | 1 fichiers' in text,'Python test file missing from static inventory')
        self.assertNotIn('Ratio couverture test',text)

    def test_word_diagrams_have_print_resolution(self):
        out=self.root/'word-images'
        r=self.run_ce('generate','docx','--path',str(self.repo),'-o',str(out),offline=True);self.assertEqual(r.returncode,0,r.stderr)
        with zipfile.ZipFile(out/'documentation.docx') as archive:
            sizes=[int.from_bytes(archive.read(n)[16:20],'big') for n in archive.namelist() if n.startswith('word/media/') and n.endswith('.png')]
        self.assertTrue(sizes and max(sizes)>400, 'Local SVG collapsed to a low-resolution 300px default width')

    def test_default_brand_and_populated_toc(self):
        out=self.root/'word-quality'
        r=self.run_ce('generate','docx','--path',str(self.repo),'-o',str(out),offline=True)
        self.assertEqual(r.returncode,0,r.stderr)
        with zipfile.ZipFile(out/'documentation.docx') as archive:
            document=archive.read('word/document.xml').decode()
            all_xml=''.join(archive.read(n).decode() for n in archive.namelist() if n.endswith('.xml'))
        self.assertTrue('example.com' not in all_xml, 'Default vendor brand leaked into the client document')
        self.assertTrue('F9' not in ''.join(__import__('xml.etree.ElementTree',fromlist=['ElementTree']).fromstring(document).itertext()), 'Word table of contents still asks the recipient to press F9')
        self.assertIn('w:anchor="ce_section_1"',document)
        self.assertNotIn('&lt;details',document)
        self.assertNotIn('mermaid.live',document)

    def test_offline_exports_and_json_are_byte_identical(self):
        for kind, artifact in [('docx','documentation.docx'),('pdf','documentation.pdf'),('html','index.html')]:
            out=self.root/kind
            first=self.run_ce('generate',kind,'--path',str(self.repo),'-o',str(out),offline=True)
            self.assertEqual(first.returncode,0,first.stderr)
            before={str(p.relative_to(out)):hashlib.sha256(p.read_bytes()).hexdigest() for p in out.rglob('*') if p.is_file()}
            second=self.run_ce('generate',kind,'--path',str(self.repo),'-o',str(out),'--json',offline=True)
            self.assertEqual(second.returncode,first.returncode,second.stderr)
            after={str(p.relative_to(out)):hashlib.sha256(p.read_bytes()).hexdigest() for p in out.rglob('*') if p.is_file()}
            self.assertTrue(before==after,f'{kind}: nondeterministic files: {[name for name in set(before)|set(after) if before.get(name)!=after.get(name)]}')
            self.assertTrue((out/artifact).is_file())


    def test_review_mixed_status(self):
        with self.provider():
            for machine in [False, True]:
                out=self.page('mixed-'+str(machine),True)
                (out/'other.md').write_text('# Other\n\n'+('Reference text without enrichment anchors. '*10))
                r=self.enrich(out,*(['--json'] if machine else []))
                self.assertEqual(r.returncode,0,r.stderr)
                meta=json.loads((out/'_meta/enrichment.json').read_text())
                self.assertEqual(meta['status'],'applied');self.assertEqual(meta['pages_modified'],1)
                self.assertEqual(meta['pages_unchanged'],1)
                if machine:self.assertEqual(json.loads(r.stdout)['status'],meta['status'])

    def test_review_default_floor_preflight(self):
        with self.provider() as requests:
            cfg=pathlib.Path(self.env['HOME'])/'.codeexplorer/chat-config.json'
            c=json.loads(cfg.read_text());c['enrichment'].pop('monolithic_max_tokens_floor');c['max_tokens']=4096;cfg.write_text(json.dumps(c))
            out=self.page('nominal',True)
            for i in range(4):(out/f'page{i}.md').write_text((out/'overview.md').read_text().replace('# Documentation',f'# Page{i}'))
            r=self.enrich(out)
            self.assertNotEqual(r.returncode,0);self.assertEqual(len(requests),0,'Nominal budget failed only after paid request')
            self.assertIn('minimum',r.stderr.lower());self.assertIn('327680',r.stderr)
            r=self.enrich(out,'--enrich-token-budget','500000','--json')
            self.assertEqual(r.returncode,0,r.stderr)
            self.assertEqual(json.loads(r.stdout)['status'],'applied')
            meta=json.loads((out/'_meta/enrichment.json').read_text())
            self.assertEqual(meta['pages_modified'],5);self.assertEqual(len(requests),5)
            self.assertLessEqual(meta['reserved_tokens'],500000)

    def test_review_legacy_stack_positive(self):
        (self.repo/'Legacy.csproj').write_text('<Project>\n<TargetFrameworkVersion>v4.8</TargetFrameworkVersion>\n<Reference Include="System.Web.Mvc, Version=5.2.7.0"><HintPath>packages/Microsoft.AspNet.Mvc.5.2.7/lib/System.Web.Mvc.dll</HintPath></Reference>\n<Reference Include="EntityFramework, Version=6.0.0.0" />\n</Project>')
        (self.repo/'packages.config').write_text('<packages>\n<package version="6.4.4" id="EntityFramework" />\n<package id="Microsoft.AspNet.Mvc" version="5.2.7" />\n</packages>')
        (self.repo/'Web.config').write_text('<configuration>\n<connectionStrings><add connectionString="SECRET_CONNECTION_VALUE" providerName="System.Data.SqlClient" /></connectionStrings>\n</configuration>')
        out=self.root/'legacy';r=self.run_ce('generate','docs','--path',str(self.repo),'-o',str(out))
        self.assertEqual(r.returncode,0,r.stderr)
        text=(out/'deployment.md').read_text()
        for fact in ['v4.8','5.2.7','6.4.4','System.Data.SqlClient','Legacy.csproj:L2','packages.config:L2','Web.config:L2']:self.assertIn(fact,text)
        self.assertNotIn('SECRET_CONNECTION_VALUE',text)
        self.assertIn('Référence d’assembly déclarée : `System.Web.Mvc, Version=5.2.7.0` — `Legacy.csproj:L3`',text)

    def test_review_generated_docs_pass_delivery_gate(self):
        subprocess.run(['git','init','-q',str(self.repo)],check=True)
        subprocess.run(['git','-C',str(self.repo),'-c','user.name=Test','-c','user.email=test@example.invalid','add','main.py','model.py','pyproject.toml'],check=True)
        for i in range(3):
            (self.repo/'main.py').write_text((self.repo/'main.py').read_text()+f'# Change {i}\n')
            subprocess.run(['git','-C',str(self.repo),'add','main.py','model.py','pyproject.toml'],check=True)
            subprocess.run(['git','-C',str(self.repo),'-c','user.name=Test','-c','user.email=test@example.invalid','commit','-qm','fixture'],check=True)
        out=self.root/'gate';r=self.run_ce('generate','docs','--path',str(self.repo),'-o',str(out));self.assertEqual(r.returncode,0,r.stderr)
        lint=self.run_ce('validate-docs','--docs-dir',str(out),'--json')
        self.assertEqual(lint.returncode,0,lint.stdout)
        self.assertEqual(json.loads(lint.stdout)['red_count'],0)

    def test_review_no_conventions_on_python_library(self):
        (self.repo/'fake.py').write_text('class Environment(BaseEnvironment):\n    pass\nclass Test(Base):\n    pass\n')
        r=self.run_ce('analyze',str(self.repo),'--skip-git','--force');self.assertEqual(r.returncode,0,r.stderr)
        out=self.root/'claims';r=self.run_ce('generate','docs','--path',str(self.repo),'-o',str(out));self.assertEqual(r.returncode,0,r.stderr)
        for page in ['overview.md','project-health.md','getting-started.md','architecture.md']:
            text=(out/page).read_text()
            for claim in ['TraceLogger','DbContext','Controllers pour','Guide Fonctionnel décrit','Services Externes détaillent','Entité BD']:
                self.assertNotIn(claim,text,page)
        dead=out/'dead-code.md'
        if dead.exists():self.assertNotIn('ASP.NET',dead.read_text())

    def test_review_metadata_without_epoch(self):
        self.env.pop('SOURCE_DATE_EPOCH')
        out=self.root/'nodate';r=self.run_ce('generate','docx','--path',str(self.repo),'-o',str(out),offline=True);self.assertEqual(r.returncode,0,r.stderr)
        with zipfile.ZipFile(out/'documentation.docx') as z:
            core=z.read('docProps/core.xml').decode();body=z.read('word/document.xml').decode()
        self.assertNotIn('1970',core);self.assertNotIn('Code Explorer ()',core)
        self.assertNotIn('Audit de code automatisé —</w:t>',body)
        r=self.run_ce('generate','pdf','--path',str(self.repo),'-o',str(out),offline=True);self.assertEqual(r.returncode,0,r.stderr)
        info=subprocess.run(['pdfinfo',str(out/'documentation.pdf')],capture_output=True,text=True,check=True).stdout
        self.assertNotIn('1970',info)

    def test_reprise2_exact_latin1_web_config_all_targets(self):
        # Exact bytes of the review's p3b.py regression fixture.
        config = '<?xml version="1.0" encoding="iso-8859-1"?>\n<configuration>\n<!-- Paramètres de la société : é à ç -->\n<connectionStrings><add name="x" connectionString="Server=a" providerName="System.Data.SqlClient"/></connectionStrings>\n</configuration>'.encode('latin-1')
        (self.repo/'Web.config').write_bytes(config)
        for kind in ['docs','docx','pdf','html','all']:
            with self.subTest(target=kind):
                out=self.root/f'latin1-{kind}'
                r=self.run_ce('generate',kind,'--path',str(self.repo),'-o',str(out),offline=True)
                self.assertEqual(r.returncode,0,r.stderr)
                artifacts={'docs': [], 'docx':['documentation.docx'], 'pdf':['documentation.pdf'], 'html':['index.html'], 'all':['documentation.docx','documentation.pdf','index.html']}
                for artifact in artifacts[kind]: self.assertTrue((out/artifact).is_file(),artifact)
                self.assertIn('System.Data.SqlClient',(out/'deployment.md').read_text())
                self.assertNotIn('Server=a',(out/'deployment.md').read_text())
                print(f'ISO-8859-1 Web.config / {kind}: code 0', flush=True)

    def test_reprise2_configuration_encodings_preserve_evidence(self):
        fixtures = {
            'Web.config': ('<configuration><!-- société é € --><add providerName="System.Data.SqlClient"/></configuration>', 'System.Data.SqlClient'),
            'Legacy.csproj': ('<Project><!-- société é € --><PropertyGroup><TargetFrameworkVersion>v4.8</TargetFrameworkVersion></PropertyGroup><ItemGroup><Reference Include="Libér"/></ItemGroup></Project>', 'Libér'),
            'packages.config': ('<packages><!-- société é € --><package id="Libér" version="1.2.3"/></packages>', 'Libér'),
        }
        for name,(content,evidence) in fixtures.items():
            for encoding in ['utf-8','cp1252','utf-16','utf-16-be']:
                with self.subTest(file=name,encoding=encoding):
                    data=content.encode(encoding)
                    if encoding=='utf-16-be': data=b'\xfe\xff'+data
                    (self.repo/name).write_bytes(data)
                    out=self.root/(name+'-'+encoding)
                    r=self.run_ce('generate','docs','--path',str(self.repo),'-o',str(out),offline=True)
                    self.assertEqual(r.returncode,0,r.stderr)
                    text=(out/'deployment.md').read_text()
                    self.assertIn(evidence,text)
                    self.assertIn(name+':L1',text)
                    print(f'{name} / {encoding}: code 0, preuve préservée', flush=True)
            (self.repo/name).unlink()

    def test_reprise2_current_dates_in_every_generated_file(self):
        import datetime, re
        self.env.pop('SOURCE_DATE_EPOCH')
        start=datetime.datetime.now(datetime.timezone.utc)
        out=self.root/'current-dates'
        r=self.run_ce('generate','all','--path',str(self.repo),'-o',str(out),offline=True)
        self.assertEqual(r.returncode,0,r.stderr)
        end=datetime.datetime.now(datetime.timezone.utc)
        files=sorted(p for p in out.rglob('*') if p.is_file())
        self.assertGreater(len(files),20)
        stale=[]
        for p in files:
            # Vendored Mermaid contains epoch constants, not generation dates.
            if p.name == 'mermaid.min.js':continue
            payloads=[p.read_bytes()]
            if p.suffix=='.docx':
                with zipfile.ZipFile(p) as z: payloads.extend(z.read(n) for n in z.namelist())
            if p.suffix=='.pdf':
                payloads.append(subprocess.run(['pdftotext',str(p),'-'],capture_output=True,check=True).stdout)
                payloads.append(subprocess.run(['pdfinfo',str(p)],capture_output=True,check=True).stdout)
            # Match the year, not Mermaid's #191970 color or its \u1970 Unicode range.
            if any(re.search(rb'\b1970\b', data) for data in payloads): stale.append(str(p.relative_to(out)))
        self.assertEqual(stale,[],'1970 in generated files: '+', '.join(stale))
        for path in ['_index.json','_meta/prompt-audit.json']:
            actual=datetime.datetime.fromisoformat(json.loads((out/path).read_text())['generatedAt'])
            self.assertTrue(start<=actual<=end,f'{path}: {actual} outside generation interval {start}..{end}')
        self.assertIn(json.loads((out/'_meta/prompt-audit.json').read_text())['generatedAt'],(out/'index.html').read_text())
        log=(out/'obsidian_vault/Log.md').read_text()
        actual=datetime.datetime.strptime(log.split('| Génération initiale')[0].splitlines()[-1].strip('| '),'%Y-%m-%d %H:%M').replace(tzinfo=datetime.timezone.utc)
        self.assertTrue(start.replace(second=0,microsecond=0)<=actual<=end)
        print(f'Dates sans epoch: {len(files)} fichiers balayés (DOCX décompressé, PDF extrait); dates réelles dans HTML, JSON et Log.md', flush=True)

    def test_reprise3_git_analytics_stay_in_audited_project(self):
        foreign=self.root/'foreign';foreign.mkdir()
        env=dict(self.env,GIT_AUTHOR_DATE='2026-10-08T12:00:00Z',GIT_COMMITTER_DATE='2026-10-08T12:00:00Z')
        def git(path,*args):
            return subprocess.run(['git','-C',str(path),*args],env=env,text=True,capture_output=True,check=True)
        def init(path):
            git(path,'init','-q');git(path,'config','user.name','Client QA');git(path,'config','user.email','client@example.invalid')
        init(foreign)
        for i in range(4):
            (foreign/'foreign-only.py').write_text(f'def foreign_{i}(): return {i}\n')
            (foreign/'foreign-helper.py').write_text(f'def foreign_helper(): return {i}\n')
            git(foreign,'add','foreign-only.py','foreign-helper.py');git(foreign,'commit','-qm',f'foreign {i}')
        audited=foreign/'client';audited.mkdir()
        (audited/'client.py').write_text('from helper import helper\ndef client():\n    return helper()\n')
        (audited/'helper.py').write_text('def helper():\n    return 2\n')
        def ce(*args,env=None):
            return subprocess.run([BINARY,*args],cwd=foreign,env=env or self.env,text=True,capture_output=True,timeout=150)
        r=ce('analyze',str(audited),'--skip-git');self.assertEqual(r.returncode,0,r.stderr)
        with self.subTest(case='archive inside foreign repository'):
            out=self.root/'archive-docs';r=ce('generate','docs','--path',str(audited),'-o',str(out));self.assertEqual(r.returncode,0,r.stderr)
            for page in ['hotspots.md','coupling.md','ownership.md']:
                with self.subTest(page=page): self.assertFalse((out/page).exists(),'Archive inherited parent Git history')
        init(audited)
        for i in range(4):
            (audited/'client.py').write_text(f'from helper import helper\ndef client():\n    return helper() + {i}\n')
            (audited/'helper.py').write_text(f'def helper():\n    return {i}\n')
            git(audited,'add','client.py','helper.py');git(audited,'commit','-qm',f'client {i}')
        import shutil
        actual_git=shutil.which('git');trace=self.root/'git-invocations.jsonl';shim=self.root/'git-shim';shim.mkdir()
        wrapper=shim/'git'
        wrapper.write_text('#!/usr/bin/python3\nimport json,subprocess,sys\nwith open('+repr(str(trace))+',"a") as f: f.write(json.dumps(sys.argv[1:])+"\\n")\nraise SystemExit(subprocess.call(['+repr(actual_git)+']+sys.argv[1:]))\n',encoding='utf-8')
        wrapper.chmod(0o700)
        if os.name == 'nt':
            recorder=shim/'record-git.py';recorder.write_text(wrapper.read_text(),encoding='utf-8')
            launcher=shim/'launcher.rs'
            launcher.write_text('fn main() { let status = std::process::Command::new('
                +json.dumps(sys.executable,ensure_ascii=False)+').arg('
                +json.dumps(str(recorder),ensure_ascii=False)+')'
                +'.args(std::env::args_os().skip(1)).status().expect("run Git recorder");'
                +'std::process::exit(status.code().unwrap_or(1)); }',encoding='utf-8')
            subprocess.run(['rustc',str(launcher),'-o',str(shim/'git.exe')],check=True,capture_output=True)
        for name,polluted in [('other cwd',False),('other cwd plus foreign Git environment',True)]:
            with self.subTest(case=name):
                out=self.root/('scoped-'+str(polluted));runenv=dict(self.env)
                runenv['PATH']=str(shim)+os.pathsep+runenv['PATH']
                if polluted:runenv.update(GIT_DIR=str(foreign/'.git'),GIT_WORK_TREE=str(foreign))
                r=ce('generate','docs','--path',str(audited),'-o',str(out),'--include-authors',env=runenv);self.assertEqual(r.returncode,0,r.stderr)
                for page in ['hotspots.md','coupling.md','ownership.md']:
                    text=(out/page).read_text();self.assertNotIn('foreign-only.py',text,page)
                    if page=='ownership.md': self.assertIn('| Client QA | 2 |',text)
                    else:
                        self.assertIn('client.py',text,page)
                        self.assertIn('helper.py',text,page)
                calls=[json.loads(line) for line in trace.read_text().splitlines()]
                self.assertTrue(calls)
                for args in calls:
                    self.assertEqual(args[0],'-C','Git invocation not explicitly scoped to audited root')
                    self.assertTrue(pathlib.Path(args[1]).is_absolute())
                    self.assertTrue(pathlib.Path(args[1]).samefile(audited))
                trace.unlink()
                print(f'Git scope: {name}, {len(calls)} commandes -C, trois pages limitées au client',flush=True)

    def test_reprise3_package_reference_child_version(self):
        (self.repo/'Child.csproj').write_text('<Project>\n<ItemGroup>\n<PackageReference Include="Serilog"><Version>3.1.1</Version></PackageReference>\n<PackageReference Include="NLog" Version="5.0.0" />\n<PackageReference Include="NoVersion" />\n<PackageReference Include="Later"><Version>7.8.9</Version></PackageReference>\n</ItemGroup>\n</Project>')
        out=self.root/'child-version';r=self.run_ce('generate','docs','--path',str(self.repo),'-o',str(out));self.assertEqual(r.returncode,0,r.stderr)
        text=(out/'deployment.md').read_text()
        self.assertIn('`Serilog` 3.1.1 — `Child.csproj:L3`',text)
        self.assertIn('`NLog` 5.0.0 — `Child.csproj:L4`',text)
        self.assertIn('`NoVersion` (version non précisée) — `Child.csproj:L5`',text)
        self.assertIn('`Later` 7.8.9 — `Child.csproj:L6`',text)

    def test_reprise3_word_relative_markdown_links_are_self_contained(self):
        out=self.root/'self-contained';r=self.run_ce('generate','docx','--path',str(self.repo),'-o',str(out),offline=True);self.assertEqual(r.returncode,0,r.stderr)
        with zipfile.ZipFile(out/'documentation.docx') as z:
            images=[n for n in z.namelist() if n.startswith('word/media/image')]
            self.assertTrue(images,'No rendered Mermaid image in generate all Word output')
            for name in images:self.assertTrue(z.read(name).startswith(b'\x89PNG\r\n\x1a\n'))
            rels=ET.fromstring(z.read('word/_rels/document.xml.rels'))
            body=ET.fromstring(z.read('word/document.xml'))
        external=[r.attrib['Target'] for r in rels if r.attrib.get('TargetMode')=='External' and '.md' in r.attrib['Target'] and '://' not in r.attrib['Target']]
        self.assertEqual(external,[],'DOCX depends on external Markdown files')
        ns={'w':'http://schemas.openxmlformats.org/wordprocessingml/2006/main'};attr='{'+ns['w']+'}'
        bookmarks={e.attrib[attr+'name'] for e in body.findall('.//w:bookmarkStart',ns)}
        anchors=[e.attrib[attr+'anchor'] for e in body.findall('.//w:hyperlink',ns) if attr+'anchor' in e.attrib]
        self.assertTrue(set(anchors)<=bookmarks,'Unresolved internal Word anchor')
        self.assertGreater(len(anchors),len(bookmarks),'Page references were not converted into internal links')

    def test_reprise3_python_deployment_uses_no_dotnet_absence_claim(self):
        out=self.root/'python-deployment';r=self.run_ce('generate','docs','--path',str(self.repo),'-o',str(out));self.assertEqual(r.returncode,0,r.stderr)
        self.assertNotIn('DbContext',(out/'deployment.md').read_text())

    def test_reprise3_unreadable_declaration_is_reported_without_aborting(self):
        config=self.repo/'Web.config';config.write_text('<configuration/>')
        locked=None
        if os.name == 'nt':
            import msvcrt
            locked=config.open('r+b')
            msvcrt.locking(locked.fileno(),msvcrt.LK_NBLCK,1)
        else:config.chmod(0)
        try:
            with self.assertRaises(PermissionError):config.read_bytes()
            out=self.root/'unreadable';r=self.run_ce('generate','all','--path',str(self.repo),'-o',str(out))
            self.assertEqual(r.returncode,0,r.stderr)
            for page in ['overview.md','deployment.md']:
                text=(out/page).read_text();self.assertIn('Web.config',text)
                self.assertIn('lecture impossible',text)
            for artifact in ['documentation.docx','documentation.pdf','index.html']:self.assertTrue((out/artifact).is_file())
        finally:
            if locked is not None:locked.close()
            else:config.chmod(0o600)

    def test_reprise3_legacy_source_encodings_are_indexed_and_documented(self):
        fixtures={
            'main.py': ('from model import Thing\ndef run(value):\n    return Thing(value).double()\ndef format_value(value):\n    return "société é" + str(run(value))\n', 'format_value'),
            'Legacy.cs': ('// société é\npublic class LegacyController : Controller {\n    public string Index() {\n        return "société é";\n    }\n}', 'LegacyController'),
            'legacy.js': ('// société é\nfunction legacyJs() { return "société é"; }', 'legacyJs'),
            'legacy.py': ('# société é\ndef legacy_python():\n    return "société é"\n', 'legacy_python'),
            'page.cshtml': ('@{ var greeting = "société é"; }\n<p>@greeting</p>', None),
        }
        for encoding in ['cp1252','utf-16']:
            with self.subTest(encoding=encoding):
                for name,(code,_) in fixtures.items():(self.repo/name).write_bytes(code.encode(encoding))
                r=self.run_ce('analyze',str(self.repo),'--force','--skip-git');self.assertEqual(r.returncode,0,r.stderr)
                self.assertNotIn('stream did not contain valid UTF-8',r.stderr)
                manifest=json.loads((self.repo/'.codeexplorer/manifest.json').read_text())
                manifest_text=json.dumps(manifest)
                for name in fixtures:self.assertIn(name,manifest_text,'Encoded source absent from file manifest')
                for _,(_,symbol) in fixtures.items():
                    if symbol:
                        result=self.run_ce('query',symbol,'--repo',str(self.repo),'--compact')
                        self.assertEqual(result.returncode,0,result.stderr)
                        import re
                        self.assertRegex(result.stdout,rf'(?m)^.*\[[^\]]+\] {re.escape(symbol)} \|','Encoded symbol absent from the index')
                out=self.root/('legacy-source-'+encoding)
                r=self.run_ce('generate','docs','--path',str(self.repo),'-o',str(out));self.assertEqual(r.returncode,0,r.stderr)
                text='\n'.join(p.read_text() for p in out.rglob('*.md'))
                for name,(_,symbol) in fixtures.items():
                    self.assertIn(name,text,'Encoded file absent from documentation')
                self.assertIn('société é',text,'Decoded source lost its accented text in documentation')
                print(f'Legacy sources {encoding}: cinq fichiers manifestés et cités, quatre symboles retrouvés par l’index, extrait accentué préservé',flush=True)

    def test_review_word_intrinsic_resolution(self):
        # An intentionally wide graph makes the SVG default width a measurable regression.
        for i in range(12):
            folder=self.repo/f'feature{i}';folder.mkdir()
            (folder/'service.py').write_text(f'def f{i}_first(v):\n    return f{i}_second(v)+f{i}_third(v)\ndef f{i}_second(v):\n    return f{i}_fourth(v)\ndef f{i}_third(v):\n    return f{i}_fifth(v)\ndef f{i}_fourth(v):\n    return v*2\ndef f{i}_fifth(v):\n    return f{i}_second(v)+v\n')
        r=self.run_ce('analyze',str(self.repo),'--skip-git','--force');self.assertEqual(r.returncode,0,r.stderr)
        out=self.root/'intrinsic';r=self.run_ce('generate','docx','--path',str(self.repo),'-o',str(out),offline=True);self.assertEqual(r.returncode,0,r.stderr)
        import re, math
        code=re.search(r'```mermaid\n(.*?)```',(out/'architecture.md').read_text(),re.S).group(1)
        source=self.root/'diagram.json';source.write_text(json.dumps(code))
        script=self.root/'measure.cjs';script.write_text("""
const fs=require('fs'),{chromium}=require('playwright');
(async()=>{const b=await require(process.argv[4]).launchOfflineBrowser(chromium,{headless:true,chromiumSandbox:true,...(process.env.CODE_EXPLORER_CHROMIUM_CHANNEL?{channel:process.env.CODE_EXPLORER_CHROMIUM_CHANNEL}:{})});try{
const p=await b.newPage();await p.route('**/*',r=>/^(about:|data:|file:|blob:)/.test(r.request().url())?r.continue():r.abort());
await p.setContent('<div id="d"></div>');await p.addScriptTag({path:process.argv[2]});
const v=await p.evaluate(async code=>{mermaid.initialize({startOnLoad:false,securityLevel:'strict',theme:'base',themeVariables:{primaryColor:'#e0f2fe',primaryBorderColor:'#0284c7',primaryTextColor:'#0f172a',secondaryColor:'#ecfdf5',tertiaryColor:'#fff7ed',lineColor:'#64748b',fontFamily:'Segoe UI, Arial, sans-serif'}});document.querySelector('#d').innerHTML=(await mermaid.render('reference',code)).svg;await document.fonts.ready;let v=document.querySelector('svg').viewBox.baseVal;return {w:v.width,h:v.height};},JSON.parse(fs.readFileSync(process.argv[3])));console.log(JSON.stringify(v));
}finally{await b.close();}})().catch(e=>{console.error(e.message);process.exit(1)});
""")
        r=self.run_ce('generate','html','--path',str(self.repo),'-o',str(out));self.assertEqual(r.returncode,0,r.stderr)
        asset=out/'mermaid.min.js'
        result=subprocess.run(['node',str(script),str(asset),str(source),str(pathlib.Path(__file__).resolve().parents[2]/'code-explorer-output/src/browser-runtime.cjs')],env=self.env,capture_output=True,text=True,check=True)
        box=json.loads(result.stdout);self.assertGreater(box['w'],800,'Fixture must have an intrinsically wide SVG');expected=(2*(math.ceil(box['w'])+32),2*(math.ceil(box['h'])+32))
        with zipfile.ZipFile(out/'documentation.docx') as z:
            sizes=[(int.from_bytes(z.read(n)[16:20],'big'),int.from_bytes(z.read(n)[20:24],'big')) for n in z.namelist() if n.startswith('word/media/') and n.endswith('.png')]
        self.assertTrue(any(abs(w-expected[0])<=4 and abs(h-expected[1])<=16 for w,h in sizes),f'Expected intrinsic SVG x2 {expected}, actual PNGs {sizes}')

    def test_review_all_contains_pdf(self):
        out=self.root/'all';out.mkdir();(out/'temoin.txt').write_text('à conserver');r=self.run_ce('generate','all','--path',str(self.repo),'-o',str(out),offline=True);self.assertEqual(r.returncode,0,r.stderr)
        for file in ['documentation.pdf','documentation.docx','index.html']:self.assertTrue((out/file).is_file(),file)
        self.assertTrue((out/'documentation.pdf').read_bytes().startswith(b'%PDF-'))
        self.assertEqual((out/'temoin.txt').read_text(),'à conserver')
        self.assertTrue((out/'mermaid.min.js').is_file())
        self.assertNotIn('cdn.jsdelivr.net',(out/'index.html').read_text())
        with zipfile.ZipFile(out/'documentation.docx') as z:
            images=[n for n in z.namelist() if n.startswith('word/media/image')]
            self.assertTrue(images,'No rendered Mermaid image in generate all Word output')
            for name in images:self.assertTrue(z.read(name).startswith(b'\x89PNG\r\n\x1a\n'))
            rels=ET.fromstring(z.read('word/_rels/document.xml.rels'))
            ids=[r.attrib['Id'] for r in rels];self.assertEqual(len(ids),len(set(ids)),'Duplicate Word relationship IDs across pages')
            for r in rels:
                target=r.attrib['Target'].split('#',1)[0]
                if target.endswith('.md'):self.assertTrue((out/target).is_file(),f'Broken Word target: {target}')

    def test_review_legacy_delivery_gate(self):
        (self.repo/'CustomerController.cs').write_text('// TODO: verify input contract\npublic class CustomerController : Controller { public string Index() { return "ok"; } }\npublic class SchoolContext : DbContext {}')
        r=self.run_ce('analyze',str(self.repo),'--force','--skip-git');self.assertEqual(r.returncode,0,r.stderr)
        out=self.root/'legacy-gate';r=self.run_ce('generate','all','--path',str(self.repo),'-o',str(out));self.assertEqual(r.returncode,0,r.stderr)
        self.assertIn('verify input contract',(out/'project-health.md').read_text(),'Source debt must remain visible')
        lint=self.run_ce('validate-docs','--docs-dir',str(out),'--json');self.assertEqual(lint.returncode,0,lint.stdout)
        self.assertEqual(json.loads(lint.stdout)['red_count'],0)
        note=next((out/'obsidian_vault/Symboles/TodoMarker').glob('*.md'))
        note.write_text(note.read_text()+'\nTODO documentation à compléter\n<!-- GNX:LEAD -->\n')
        lint=self.run_ce('validate-docs','--docs-dir',str(out),'--json');self.assertEqual(lint.returncode,2)
        counts=json.loads(lint.stdout)['by_kind'];self.assertEqual(counts['residual_todo'],1);self.assertEqual(counts['unfilled_anchor'],1)

    def test_review_reserved_mermaid_identifier(self):
        (self.repo/'Scope.cs').write_text('class Scope { public void End() { Dispose(); } public void Dispose() {} }')
        r=self.run_ce('analyze',str(self.repo),'--force','--skip-git');self.assertEqual(r.returncode,0,r.stderr)
        out=self.root/'reserved';r=self.run_ce('generate','docs','--path',str(self.repo),'-o',str(out));self.assertEqual(r.returncode,0,r.stderr)
        pages='\n'.join(p.read_text() for p in (out/'modules').glob('*.md'))
        self.assertIn('End',pages)
        self.assertNotRegex(pages,r'(?m)^\s+end\[', 'Mermaid reserved identifier in generated module')
        r=self.run_ce('generate','pdf','--path',str(self.repo),'-o',str(out),offline=True);self.assertEqual(r.returncode,0,r.stderr)

if __name__=='__main__': unittest.main(verbosity=2)
