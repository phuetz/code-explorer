#!/usr/bin/env python3
"""OfflineDocuments black-box regressions: offline PDF/DOCX (B4, B5) and presentation (B8).

Run: python3 scripts/test-offline-documents.py --cli /absolute/path/code-explorer
Requires Node/Playwright/Chromium (as for the PDF), Poppler (pdftotext),
bwrap (network namespace without privileges) and strace. A missing tool skips
the tests that need it, with the reason: never a silent pass.
"""
import argparse
import ipaddress
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest
import zipfile

ROOT = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument('--cli', required=True)
args, unittest_args = parser.parse_known_args()
CLI = str(Path(args.cli).resolve())

OFFLINE = ['bwrap', '--dev-bind', '/', '/', '--unshare-net', '--']
DIAGRAMS_MD = ('# Rendu OfflineDocuments\n\n```mermaid\nflowchart TD\n A[Analyse] --> B[Documentation]\n```\n\n'
               '```mermaid\nsequenceDiagram\n Client->>Moteur: Générer\n Moteur-->>Client: PDF\n```\n')
LONG_PATHS = ['MrAdvice.Weaver/Annotation/MarkedNode.cs',
              'MrAdvice.Weaver/Annotation/MarkerDefinition.cs',
              'MrAdvice.Weaver/AuditTimer.cs']
FIXTURE = {
    'src/Shared/Log.cs': 'namespace Shop.Shared {\n public static class Log {\n'
                         '  public static void Write(string m) { System.Console.WriteLine(m); }\n }\n}\n',
    'src/Shared/Clock.cs': 'namespace Shop.Shared {\n public static class Clock {\n'
                           '  public static System.DateTime Now() { Log.Write("now"); return System.DateTime.Now; }\n }\n}\n',
    'src/Billing/InvoiceService.cs': 'using Shop.Shared;\nnamespace Shop.Billing {\n public class InvoiceService {\n'
                                     '  public decimal Total(decimal a) { Log.Write("total"); Clock.Now(); return Round(a * 1.2m); }\n'
                                     '  private decimal Round(decimal v) { return System.Math.Round(v, 2); }\n }\n}\n',
    'src/Billing/TaxRules.cs': 'using Shop.Shared;\nnamespace Shop.Billing {\n public class TaxRules {\n'
                               '  public decimal Rate() { Log.Write("rate"); return 0.2m; }\n }\n}\n',
    'src/Orders/OrderService.cs': 'using Shop.Billing;\nusing Shop.Shared;\nnamespace Shop.Orders {\n public class OrderService {\n'
                                  '  private readonly InvoiceService _invoices = new InvoiceService();\n'
                                  '  public decimal Place(decimal a) { Log.Write("place"); return _invoices.Total(a); }\n'
                                  '  public decimal Cancel(decimal a) { Log.Write("cancel"); return -_invoices.Total(a); }\n }\n}\n',
    'src/Orders/OrderQueue.cs': 'using Shop.Shared;\nnamespace Shop.Orders {\n public class OrderQueue {\n'
                                '  private readonly OrderService _orders = new OrderService();\n'
                                '  public void Drain() { Log.Write("drain"); _orders.Place(1m); Clock.Now(); }\n }\n}\n',
}

# ASP.NET MVC 5 / EF6 project: exercises the MVC pages (controllers, actions,
# views, entities, services, AJAX, external calls). Identifiers avoid the
# marker words below, so any hit comes from the generator, not the code.
MVC_FIXTURE = {
    'Shop.Web/Front/OrdersController.cs': (
        'using System.Web.Mvc;\nusing Shop.Web.Services;\nnamespace Shop.Web.Front {\n'
        ' public class OrdersController : Controller {\n'
        '  private readonly IOrderService _orders;\n'
        '  public OrdersController(IOrderService orders) { _orders = orders; }\n'
        '  public ActionResult Index() { return View(_orders.ListAll()); }\n'
        '  [HttpPost]\n'
        '  public ActionResult Create(string buyer) { _orders.Place(buyer); return RedirectToAction("Index"); }\n'
        '  public JsonResult Totals() { return Json(_orders.Total(), JsonRequestBehavior.AllowGet); }\n'
        ' }\n}\n'),
    'Shop.Web/Front/BuyersController.cs': (
        'using System.Web.Mvc;\nusing Shop.Web.Persistence;\nnamespace Shop.Web.Front {\n'
        ' public class BuyersController : Controller {\n'
        '  private readonly ShopContext _db = new ShopContext();\n'
        '  public ActionResult Show(int id) { return View(_db.Buyers.Find(id)); }\n'
        ' }\n}\n'),
    'Shop.Web/Services/IOrderService.cs': (
        'using System.Collections.Generic;\nusing Shop.Web.Models;\nnamespace Shop.Web.Services {\n'
        ' public interface IOrderService {\n  IEnumerable<Order> ListAll();\n'
        '  void Place(string buyer);\n  decimal Total();\n }\n}\n'),
    'Shop.Web/Services/OrderService.cs': (
        'using System.Collections.Generic;\nusing System.Linq;\nusing System.Net.Http;\n'
        'using Shop.Web.Persistence;\nusing Shop.Web.Models;\nnamespace Shop.Web.Services {\n'
        ' public class OrderService : IOrderService {\n'
        '  private readonly ShopContext _db = new ShopContext();\n'
        '  private readonly HttpClient _payments = new HttpClient();\n'
        '  public IEnumerable<Order> ListAll() { return _db.Orders.ToList(); }\n'
        '  public void Place(string buyer) { _db.Orders.Add(new Order { Buyer = buyer }); _db.SaveChanges(); Notify(buyer); }\n'
        '  public decimal Total() { return _db.Orders.Sum(o => o.Amount); }\n'
        '  private void Notify(string buyer) { _payments.PostAsync("https://payments.example.invalid/api/notify", null); }\n'
        ' }\n}\n'),
    'Shop.Web/Models/Order.cs': (
        'namespace Shop.Web.Models {\n public class Order {\n  public int Id { get; set; }\n'
        '  public string Buyer { get; set; }\n  public decimal Amount { get; set; }\n'
        '  public virtual Buyer Owner { get; set; }\n }\n}\n'),
    'Shop.Web/Models/Buyer.cs': (
        'using System.Collections.Generic;\nnamespace Shop.Web.Models {\n public class Buyer {\n'
        '  public int Id { get; set; }\n  public string FullName { get; set; }\n'
        '  public virtual ICollection<Order> Orders { get; set; }\n }\n}\n'),
    'Shop.Web/Persistence/ShopContext.cs': (
        'using System.Data.Entity;\nusing Shop.Web.Models;\nnamespace Shop.Web.Persistence {\n'
        ' public class ShopContext : DbContext {\n  public DbSet<Order> Orders { get; set; }\n'
        '  public DbSet<Buyer> Buyers { get; set; }\n }\n}\n'),
    'Shop.Web/Views/Orders/Index.cshtml': (
        '@model IEnumerable<Shop.Web.Models.Order>\n<h2>Orders</h2>\n@Html.Partial("_Totals")\n'
        "<script>\n  $.ajax({ url: '/Orders/Totals', type: 'GET' });\n</script>\n"),
    'Shop.Web/Views/Orders/_Totals.cshtml': '<div id="totals"></div>\n',
    'Shop.Web/Views/Buyers/Show.cshtml': '@model Shop.Web.Models.Buyer\n<h2>@Model.FullName</h2>\n',
    'Shop.Web/Web.config': (
        '<?xml version="1.0"?>\n<configuration>\n  <connectionStrings>\n'
        '    <add name="ShopContext" connectionString="Data Source=.;Initial Catalog=Shop" '
        'providerName="System.Data.SqlClient" />\n  </connectionStrings>\n'
        '  <appSettings><add key="PaymentsUrl" value="https://payments.example.invalid" /></appSettings>\n'
        '</configuration>\n'),
}

# Words that only belong to one language. A French document must contain none
# of EN_MARKERS, an English one none of FR_MARKERS nor any accented word, once
# code, paths, identifiers and link targets are removed.
EN_MARKERS = set("""
the of and with from this that these those which who where when what how is are was were be been
has have had by to for into onto at an it its their there than then not yes
file files method methods call calls called calling caller callers graph members member entry entries
reading path paths primary summary details detail views view layer entities other others
internal incoming outgoing symbol symbols start follow understand next see also overview getting started
hotspot hotspots coupling ownership temporal dependencies dependency related used uses using returns
flow flows step steps coverage quality low high none dead purpose relationship relationships
property properties sequence diagram diagrams request requests access route routes endpoint endpoints
value values name names count lines line size complexity risk author authors changes unknown missing
read ask key data model context database community class function constructor enum field fields
table found list here only each every all most more less first last new
""".split())
FR_MARKERS = set("""
le la les des du de et pour avec dans sur par une un est sont ce cette ces qui que dont où ne pas
fichier fichiers méthode méthodes appel appels appelé appelée appelle graphe membres membre entrée entrées
lecture chemin résumé détail détails vue vues couche entité entités autre autres interne internes entrant
entrants sortant sortants symbole symboles voir aussi étape étapes flux couverture qualité faible élevé
aucun aucune oui mort pivots données processus composant composants propriété propriétés valeur valeurs
références déroulé santé carte parcours prise environnement déploiement liste modèle contrôleur contrôleurs
généré générée nombre lignes taille risque auteur auteurs inconnu manquant clé principal principale
principaux contexte communauté classe fonction constructeur champ champs trouvé chaque tous toutes plus
""".split())
ACCENTED = __import__('re').compile(r'[àâäçéèêëîïôöùûüÿœæÀÂÄÇÉÈÊËÎÏÔÖÙÛÜŸŒÆ]')


def prose_of_markdown(text):
    """Text a reader sees as prose: no code, paths, identifiers or link targets.
    Mermaid blocks keep their labels (they are document text too)."""
    re_ = __import__('re')
    out = []
    in_fence, fence_is_mermaid = False, False
    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith('```'):
            if not in_fence:
                in_fence, fence_is_mermaid = True, stripped[3:].strip() == 'mermaid'
            else:
                in_fence = False
            continue
        if in_fence:
            if fence_is_mermaid:
                labels = re_.findall(r'\[([^\]]*)\]|\(([^)]*)\)|\{([^}]*)\}|\|([^|]*)\||"([^"]*)"', line)
                out.extend(part for group in labels for part in group if part)
                message = re_.search(r'(?:->>|-->>|->|-->|-x|--x)[^:]*:(.*)$', line)
                if message:
                    out.append(message.group(1))
                note = re_.search(r'^\s*Note (?:left of|right of|over) [^:]+:(.*)$', line)
                if note:
                    out.append(note.group(1))
            continue
        line = re_.sub(r'<!--.*?-->', ' ', line)
        line = re_.sub(r'`[^`]*`', ' ', line)
        line = re_.sub(r'\]\([^)]*\)', '] ', line)
        line = re_.sub(r'<[^>]+>', ' ', line)
        line = re_.sub(r'https?://\S+', ' ', line)
        line = re_.sub(r'@\w+', ' ', line)                  # Razor directives (@model)
        line = re_.sub(r'\S*[/\\]\S*', ' ', line)        # paths
        line = re_.sub(r'\b\w+\.(cs|cshtml|js|config|csproj|json|md)\b', ' ', line)
        out.append(line)
    return '\n'.join(out)


def foreign_words(text, lang):
    """(word, context) pairs in `text` that belong to the other language."""
    re_ = __import__('re')
    hits = []
    for line in text.splitlines():
        for word in re_.findall(r"[^\W\d_]+", line):
            lower = word.lower()
            if lang == 'fr' and lower in EN_MARKERS:
                hits.append((word, line.strip()[:120]))
            elif lang == 'en' and (lower in FR_MARKERS or ACCENTED.search(word)):
                hits.append((word, line.strip()[:120]))
    return hits


def require(*tools):
    missing = [tool for tool in tools if not shutil.which(tool)]
    if missing:
        raise unittest.SkipTest('NOT RUN: missing ' + ', '.join(missing))


def external_network_operations(trace):
    """Reject external TCP connections and outgoing data, including connected UDP.

    Chromium probes its IPv6 route with UDP connect()+getsockname(), without
    transmitting a datagram. Permit only this exact probe; sending data on that
    socket still fails. The owned loopback deny proxy is allowed.
    strace -yy is essential to identify connected UDP writes.
    """
    violations = []
    for line in trace.splitlines():
        is_connect = 'connect(' in line
        is_send = re.search(r'\b(?:write|writev|sendto|sendmsg|sendmmsg)\(', line)
        if not (is_connect or is_send):
            continue
        destinations = re.findall(r'inet_addr\("([^"\n]+)"\)', line)
        destinations += re.findall(r'inet_pton\(AF_INET6, "([^"\n]+)"', line)
        for ipv6, ipv4 in re.findall(r'->(?:\[([^]\n]+)\]|([0-9.]+)):\d+', line):
            destinations.append(ipv6 or ipv4)
        external = [ip for ip in destinations if not ipaddress.ip_address(ip).is_loopback]
        if not external:
            continue
        route_probe = (is_connect and '<UDPv6:[' in line
                       and external == ['2001:4860:4860::8888']
                       and 'sin6_port=htons(443)' in line)
        if not route_probe:
            violations.append(line)
    return violations


class NetworkTrace(unittest.TestCase):
    probe = '1 connect(21<UDPv6:[42]>, {sa_family=AF_INET6, sin6_port=htons(443), inet_pton(AF_INET6, "2001:4860:4860::8888", &sin6_addr)}, 28) = 0'

    def test_route_probe_without_data_is_not_a_packet(self):
        self.assertEqual(external_network_operations(self.probe), [])

    def test_tcp_attempt_to_same_address_is_rejected(self):
        self.assertEqual(len(external_network_operations(self.probe.replace('UDPv6', 'TCPv6'))), 1)

    def test_data_sent_on_connected_probe_socket_is_rejected(self):
        trace = self.probe + '\n1 write(21<UDPv6:[[::1]:123->[2001:4860:4860::8888]:443]>, "secret", 6) = 6'
        self.assertEqual(len(external_network_operations(trace)), 1)

    def test_unconnected_external_udp_is_rejected(self):
        trace = '1 sendto(4<UDP:[42]>, "secret", 6, 0, {sa_family=AF_INET, sin_port=htons(53), sin_addr=inet_addr("8.8.8.8")}, 16) = 6'
        self.assertEqual(len(external_network_operations(trace)), 1)

    def test_owned_loopback_proxy_is_allowed(self):
        trace = '1 connect(4<TCP:[42]>, {sa_family=AF_INET, sin_port=htons(12345), sin_addr=inet_addr("127.0.0.1")}, 16) = 0'
        self.assertEqual(external_network_operations(trace), [])


class OfflineDocuments(unittest.TestCase):
    def setUp(self):
        (ROOT / '_qa').mkdir(exist_ok=True)
        self.tmp = tempfile.TemporaryDirectory(prefix='ce-offline-', dir=ROOT / '_qa')
        self.root = Path(self.tmp.name)
        (self.root / 'tmp').mkdir()
        self.env = dict(os.environ, HOME=str(self.root), USERPROFILE=str(self.root),
                        CODE_EXPLORER_HOME=str(self.root / 'registry'),
                        TMPDIR=str(self.root / 'tmp'), NO_COLOR='1')
        for key in ('ANTHROPIC_API_KEY', 'OPENAI_API_KEY', 'CODE_EXPLORER_API_KEY',
                    'CODE_EXPLORER_MERMAID_PLACEHOLDER', 'CODE_EXPLORER_KROKI_URL'):
            self.env.pop(key, None)

    def tearDown(self):
        self.tmp.cleanup()

    def run_cli(self, *argv, wrap=(), cwd=None):
        result = subprocess.run([*wrap, CLI, *argv], env=self.env, text=True, cwd=cwd,
                                capture_output=True, timeout=300)
        print(f'COMMAND {[*wrap, *argv]}: exit={result.returncode}\n'
              f'{result.stdout[-3000:]}{result.stderr[-3000:]}')
        return result

    def traced(self, *argv, cwd=None):
        trace = self.root / 'connect.trace'
        result = self.run_cli(*argv, cwd=cwd, wrap=['strace', '-f', '-qq', '-yy', '-e', 'trace=network,write,writev',
                                                    '-o', str(trace)])
        return result, trace.read_text()

    def fixture_repo(self):
        repo = self.root / 'shop'
        for name, content in FIXTURE.items():
            path = repo / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content)
        for cmd in (['init', '-q'], *(['add', str(p.relative_to(repo))] for p in sorted(repo.rglob('*')) if p.is_file()),
                    ['-c', 'user.name=OfflineDocuments', '-c', 'user.email=j2@example.invalid', 'commit', '-qm', 'fixture']):
            subprocess.run(['git', '-C', str(repo), *cmd], check=True, capture_output=True)
        self.assertEqual(self.run_cli('analyze', str(repo)).returncode, 0)
        return repo

    def language_repo(self):
        repo = self.root / 'shopapp'
        for name, content in {**FIXTURE, **MVC_FIXTURE}.items():
            path = repo / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content)
        for cmd in (['init', '-q'], *(['add', str(p.relative_to(repo))] for p in sorted(repo.rglob('*')) if p.is_file()),
                    ['-c', 'user.name=OfflineDocuments', '-c', 'user.email=j2@example.invalid', 'commit', '-qm', 'fixture']):
            subprocess.run(['git', '-C', str(repo), *cmd], check=True, capture_output=True)
        self.assertEqual(self.run_cli('analyze', str(repo)).returncode, 0)
        return repo

    def docx_parts(self, path):
        with zipfile.ZipFile(path) as docx:
            document = docx.read('word/document.xml').decode()
            images = [n for n in docx.namelist() if n.startswith('word/media/')]
        return document, images

    # ── B4: PDF without network ────────────────────────────────────────────

    def test_B4_pdf_renders_diagrams_with_network_cut(self):
        require('bwrap', 'pdftotext')
        md = self.root / 'diagrams.md'
        md.write_text(DIAGRAMS_MD)
        result = self.run_cli('generate', 'pdf', '--input', str(md), wrap=OFFLINE)
        self.assertEqual(result.returncode, 0, 'PDF generation failed without network')
        self.assertIn('Mermaid: 2/2 diagrams rendered', result.stdout)
        text = subprocess.check_output(['pdftotext', str(md.with_suffix('.pdf')), '-'], text=True)
        self.assertNotIn('flowchart TD', text, 'raw Mermaid was printed instead of a diagram')
        self.assertNotIn('sequenceDiagram', text)

    def test_B4_pdf_sends_no_external_traffic(self):
        require('strace')
        md = self.root / 'diagrams.md'
        md.write_text(DIAGRAMS_MD)
        result, trace = self.traced('generate', 'pdf', '--input', str(md))
        self.assertEqual(result.returncode, 0)
        self.assertEqual(external_network_operations(trace), [], 'PDF generation attempted external TCP traffic or sent a datagram')

    # ── B5: DOCX diagrams rendered locally ─────────────────────────────────

    def test_B5_docx_renders_diagrams_with_network_cut(self):
        require('bwrap')
        repo = self.fixture_repo()
        result = self.run_cli('generate', 'docx', '--path', str(repo), wrap=OFFLINE)
        self.assertEqual(result.returncode, 0, 'DOCX generation failed without network')
        docs = repo / '.codeexplorer/docs'
        sources = sum(p.read_text().count('```mermaid') for p in docs.rglob('*.md'))
        self.assertGreater(sources, 0, 'fixture produced no diagram: the test proves nothing')
        document, images = self.docx_parts(docs / 'documentation.docx')
        self.assertGreater(len(images), 0, 'no diagram image in the DOCX')
        self.assertNotIn('mermaid.live', document)
        self.assertNotIn('Diagramme non rendu', document)
        self.assertNotIn('Diagram not rendered', document)
        self.assertNotRegex(document, r'>\s*(flowchart|graph) (TD|LR)\b', 'raw Mermaid source in the DOCX')

    def test_B5_docx_sends_no_external_traffic(self):
        require('strace')
        repo = self.fixture_repo()
        result, trace = self.traced('generate', 'docx', '--path', str(repo))
        self.assertEqual(result.returncode, 0)
        self.assertEqual(external_network_operations(trace), [], 'DOCX generation attempted external TCP traffic or sent a datagram')
        _, images = self.docx_parts(repo / '.codeexplorer/docs/documentation.docx')
        self.assertGreater(len(images), 0)

    # ── B8: presentation ───────────────────────────────────────────────────

    def test_B8_line_breaks_are_rendered_not_printed(self):
        require('pdftotext')
        repo = self.fixture_repo()
        # Diagrams are B5's business: keep them as text so this test only
        # looks at table cells.
        self.env['CODE_EXPLORER_MERMAID_PLACEHOLDER'] = '1'
        self.assertEqual(self.run_cli('generate', 'docx', '--path', str(repo)).returncode, 0)
        docs = repo / '.codeexplorer/docs'
        self.assertIn('<br>', (docs / 'code-map.md').read_text(),
                      'fixture has no <br> cell: the test proves nothing')
        document, _ = self.docx_parts(docs / 'documentation.docx')
        self.assertNotIn('&lt;br', document, 'literal <br> printed in the DOCX')
        self.assertEqual(self.run_cli('generate', 'pdf', '--path', str(repo)).returncode, 0)
        text = subprocess.check_output(['pdftotext', str(docs / 'documentation.pdf'), '-'], text=True)
        self.assertNotIn('<br', text, 'literal <br> printed in the PDF')

    def test_B8_wide_table_is_neither_clipped_nor_shrunk(self):
        require('pdftotext')
        md = self.root / 'table.md'
        files = '<br>'.join(f'`{p}`' for p in LONG_PATHS)
        md.write_text('# Carte\n\nParagraphe de référence pour mesurer la taille du texte imprimé.\n\n'
                      '| Module | Fichiers | Symboles | Entrées | Entrant | Sortant | Fichiers pivots |\n'
                      '|---|---|---|---|---|---|---|\n'
                      f'| Weaver | 28 | 113 | 0 | 24 | 27 | {files} |\n')
        self.assertEqual(self.run_cli('generate', 'pdf', '--input', str(md)).returncode, 0)
        pdf = str(md.with_suffix('.pdf'))
        flat = re.sub(r'\s+', '', subprocess.check_output(['pdftotext', pdf, '-'], text=True))
        problems = [f'{path} clipped at the right edge of the page'
                    for path in LONG_PATHS if path not in flat]
        # Chromium shrinks the whole document when a table is too wide: the
        # reference paragraph (10.5 pt) must keep its size.
        bbox = subprocess.check_output(['pdftotext', '-bbox', pdf, '-'], text=True)
        heights = [float(y2) - float(y1) for y1, y2 in re.findall(
            r'yMin="([\d.]+)" xMax="[\d.]+" yMax="([\d.]+)">(?:Paragraphe|référence|mesurer)<', bbox)]
        self.assertTrue(heights, 'reference paragraph not found')
        if min(heights) <= 10.0:
            problems.append(f'text shrunk to fit a too-wide table: word heights {heights} pt')
        self.assertEqual(problems, [])

    def test_B8_one_language_per_document(self):
        require('pdftotext')
        repo = self.language_repo()
        self.env['CODE_EXPLORER_MERMAID_PLACEHOLDER'] = '1'
        docs = repo / '.codeexplorer/docs'
        # Fixed texts of the PDF and DOCX templates, per language.
        fixed = {
            'fr': (['TABLE DES MATIÈRES', 'Généré par Code Explorer'], ['Table des matières']),
            'en': (['TABLE OF CONTENTS', 'Generated by Code Explorer'], ['Table of Contents']),
        }
        report = []
        for lang, other in (('fr', 'en'), ('en', 'fr')):
            result = self.run_cli('generate', 'docx', '--path', str(repo), '--lang', lang)
            self.assertEqual(result.returncode, 0, f'--lang {lang} rejected')
            pages = sorted(docs.rglob('*.md'))
            self.assertGreater(len(pages), 15, 'fixture produced too few pages to prove anything')
            for page in pages:
                prose = prose_of_markdown(page.read_text())
                for word, context in foreign_words(prose, lang):
                    report.append(f'[{lang}] {page.relative_to(docs)}: {word!r} in {context!r}')
            index = __import__('json').loads((docs / '_index.json').read_text())
            titles = []
            def walk(nodes):
                for node in nodes:
                    titles.append(node.get('title', ''))
                    walk(node.get('children', []))
            walk(index.get('pages', []))
            for word, context in foreign_words('\n'.join(titles), lang):
                report.append(f'[{lang}] _index.json title: {word!r} in {context!r}')
            document, _ = self.docx_parts(docs / 'documentation.docx')
            for expected in fixed[lang][1]:
                if expected not in document:
                    report.append(f'[{lang}] DOCX lacks {expected!r}')
            for unexpected in fixed[other][1]:
                if unexpected in document:
                    report.append(f'[{lang}] DOCX contains {unexpected!r}')
            result = self.run_cli('generate', 'pdf', '--path', str(repo), '--lang', lang)
            self.assertEqual(result.returncode, 0)
            text = subprocess.check_output(['pdftotext', str(docs / 'documentation.pdf'), '-'], text=True)
            for expected in fixed[lang][0]:
                if expected not in text:
                    report.append(f'[{lang}] PDF lacks {expected!r}')
            for unexpected in fixed[other][0]:
                if unexpected in text:
                    report.append(f'[{lang}] PDF contains {unexpected!r}')
        if report:
            words = __import__('collections').Counter(line.split(': ')[1].split(' in ')[0]
                                                      for line in report if ': ' in line)
            summary = ', '.join(f'{w} x{n}' for w, n in words.most_common(40))
            self.fail(f'{len(report)} foreign-language hits. Most frequent: {summary}\n' + '\n'.join(report))


if __name__ == '__main__':
    unittest.main(argv=[__file__, *unittest_args], verbosity=2)
