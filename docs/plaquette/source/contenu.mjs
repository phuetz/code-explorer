import { readFileSync } from 'node:fs'
export const nom = 'Code Explorer'
export const couleurs = { encre: '#101827', encre2: '#33415a', gris: '#5f6f88', trait: '#d2dae6', fond: '#edf1f6', accent: '#0b7f9e', sombre: '#101827', clair: '#c4d2e4' }
export const css = `.graphe{margin:auto -14mm 0;background:var(--sombre);color:#fff;padding:7mm 14mm 6mm}.graphe svg{display:block;width:182mm;height:152mm;overflow:visible}
.graphe text{font-family:Code;fill:#e5edf8}.graphe .leg{font-family:Titre;fill:#c4d2e4}.graphe .nb{font-family:Titre;font-weight:760;fill:#fff}
.bilan{display:flex;gap:6mm;align-items:baseline;margin-top:5mm}.bilan b{font-size:30pt;font-weight:760;line-height:1;letter-spacing:-.03em;color:var(--accent);font-variation-settings:'opsz' 96}.bilan p{font-size:10.6pt;line-height:1.42;color:var(--encre2)}`
// Real output of `code-explorer impact find_cycles --direction upstream` on the source code of Code Explorer (21 December 2026).
const g = JSON.parse(readFileSync(new URL('graphe.json', import.meta.url), 'utf8'))
const cle = n => n[0] + '|' + n[1]
const dessin = t => {
  const X = [29, 58, 117, 136, 154, 171], H = 134, pos = new Map(), niveaux = [0, 1, 2, 3, 4, 5].map(d => g.n.filter(n => n[2] === d))
  const parents = n => g.e.filter(e => cle(e[0]) === cle(n)).map(e => pos.get(cle(e[1]))?.[1] ?? 0)
  const ordre = ['detect_cycles', 'main', 'build_audit']
  niveaux[1].sort((a, b) => (ordre.indexOf(a[0]) + 1 || 9) - (ordre.indexOf(b[0]) + 1 || 9) || (a[0] < b[0] ? -1 : 1))
  const bout = n => 4 + Math.max(...couper(n[0]).map(l => l.length)) * 1.56
  niveaux.forEach((ns, d) => {
    if (d > 1) ns.sort((a, b) => { const m = v => v.reduce((x, y) => x + y, 0) / (v.length || 1); return m(parents(a)) - m(parents(b)) || (a[0] < b[0] ? -1 : 1) })
    const total = ns.length
    ns.forEach((n, i) => pos.set(cle(n), [X[d], 16 + (H - 4) * (total === 1 ? .5 : d === 0 ? .5 : d === 2 ? (i + .5) / total : d === 5 ? .3 + i * .2 : (i + .5) / total)]))
  })
  const traits = g.e.map(([a, b]) => { const [x0, y1] = pos.get(cle(b)), [x2, y2] = pos.get(cle(a)), d = g.n.find(n => cle(n) === cle(a))[2], x1 = d === 2 ? x0 + bout(b) : x0, m = (x1 + x2) / 2; return `<path d="M${x1} ${y1}C${m} ${y1} ${m} ${y2} ${x2} ${y2}" fill="none" stroke="#69c7df" stroke-width="${d === 1 ? .55 : .24}" opacity="${d === 1 ? .95 : .5}"/>` }).join('')
  const points = g.n.map(n => { const [x, y] = pos.get(cle(n)), d = n[2]; return `<circle cx="${x}" cy="${y}" r="${[2.6, 1.35, 1.1, .8, .8, .8][d]}" fill="${d === 0 ? '#ffb454' : d < 3 ? '#69c7df' : '#8fb4cc'}"/>` + (d === 1 ? couper(n[0]).map((l, i, a) => `<text x="${x + 2.6}" y="${y + 1 + (i - (a.length - 1) / 2) * 3.1}" font-size="2.55" stroke="#101827" stroke-width="1.1" paint-order="stroke">${l}</text>`).join('') : '') }).join('')
  const col = t.colonnes.map(([n, l], i) => `<text class="nb" x="${X[i + 1] - 1.2}" y="4.6" font-size="6.4">${n}</text><text class="leg" x="${X[i + 1] - 1.2}" y="8.8" font-size="2.9">${l}</text>`).join('')
  return `<svg viewBox="0 0 182 152" role="img" aria-label="${t.alt}">${col}${traits}${points}<text x="24.5" text-anchor="end" y="${16 + (H - 4) / 2 + .2}" font-size="3.5" font-weight="700" fill="#ffb454" style="fill:#ffb454">find_cycles</text><text class="leg" x="24.5" text-anchor="end" y="${16 + (H - 4) / 2 + 4.2}" font-size="2.7">${t.racine}</text></svg>`
}
const couper = s => { if (s.length < 31) return [s]; const m = s.split('_'), l = ['']; for (const w of m) { const a = l[l.length - 1]; if ((a + w).length > 26) l.push(w + '_'); else l[l.length - 1] = a + w + '_' } l[l.length - 1] = l[l.length - 1].slice(0, -1); return l }
const heros = t => `<div class="graphe">${dessin(t)}</div><div class="bilan"><b>57</b><p>${t.bilan}</p></div>`
const install = 'cargo install --locked --git \\\n  https://github.com/phuetz/code-explorer \\\n  code-explorer-cli'
export const langues = [{
  lang: 'fr', fichier: 'code-explorer.fr.pdf', titre: 'Code Explorer : la carte de votre code', etiquette: 'Tourne sur votre ordinateur',
  h1: '« Qu’est-ce qui casse si je modifie cette fonction ? »',
  chapo: 'Code Explorer dresse une carte de votre code et répond avec les noms, les fichiers et les lignes à vérifier. Vous l’interrogez vous-même, ou votre agent de code le fait.',
  heros: heros({ alt: 'Graphe des appelants de find_cycles, sur cinq niveaux', racine: 'à modifier', colonnes: [['8', 'l’appellent directement'], ['6', 'au rang 2'], ['23', 'au rang 3'], ['17', 'au rang 4'], ['3', 'au rang 5']], bilan: 'endroits à regarder avant de toucher à <code>find_cycles</code>, dans le code de Code Explorer lui-même. C’est la vraie réponse de <code>code-explorer impact find_cycles --direction upstream</code>.' }),
  depot: 'github.com/phuetz/code-explorer',
  verso: `<div class="large"><h2>Comment ça marche</h2><ol class="etapes"><li>Une commande lit vos fichiers et relie les fonctions, les imports et les appels.</li><li>La carte est rangée dans votre projet. L’analyse, la recherche et l’impact n’ont besoin ni de compte ni de clé d’API.</li><li>Vous posez vos questions en ligne de commande, ou vous laissez faire Claude Code, Codex, Cursor et d’autres agents.</li></ol></div>
<div><h2>Les commandes du quotidien</h2><table><tr><td><code>analyze .</code></td><td>Dresse la carte du projet</td></tr><tr><td><code>query nom</code></td><td>Trouve une fonction, une classe ou un fichier</td></tr><tr><td><code>context nom</code></td><td>Montre qui l’appelle et ce qu’elle appelle</td></tr><tr><td><code>impact nom</code></td><td>Montre ce qu’une modification peut toucher</td></tr><tr><td><code>status</code></td><td>Dit si la carte est à jour</td></tr></table></div>
<div><h2>Langages</h2><p>Les appels sont suivis d’un fichier à l’autre en Python, JavaScript, TypeScript, Java, Kotlin, Go, Rust, C, C++, C#, PHP, Ruby et Swift.</p><p>Ils le sont à l’intérieur d’un fichier en Bash, Scala et SQL. La prise en charge de Razor, Terraform, Rattle, COBOL, VB6/VBA et Fortran est partielle.</p></div>
<div><h2>Installer et connecter</h2><p>Il faut Rust 1.88 ou plus récent et un compilateur C/C++. La seconde commande branche les agents installés sur votre ordinateur.</p><pre>${install}\n\ncode-explorer mcp-install --detect</pre></div>
<div><h2>À savoir avant de l’adopter</h2><ul class="pts"><li>La carte est une approximation. Certains appels ne se décident qu’à l’exécution, et elle peut les manquer.</li><li>Elle vieillit quand le code change. Une commande la met à jour, à la main ou après chaque commit.</li><li>L’usage est libre dans votre entreprise. Il faut une licence commerciale pour en faire un service vendu à des tiers.</li></ul></div>`,
  offre: { h2: 'Plus personne ne maîtrise votre logiciel ?', texte: '<p>Agile Up cartographie votre code, repère les zones à risque et vous remet un rapport d’audit avec un plan d’action classé par priorité. La prestation se fait sur devis.</p><p><a href="https://www.agile-up.com/services/patrimoine-logiciel">agile-up.com/services/patrimoine-logiciel</a> &nbsp;·&nbsp; <a href="mailto:contact@agile-up.com">contact@agile-up.com</a></p>', qr: 'Le code et la documentation' },
  pied: '<span>Code Explorer est édité par Agile Up, à Vincennes. Business Source License 1.1.</span><span>Décembre 2026</span>',
}, {
  lang: 'en', fichier: 'code-explorer.en.pdf', titre: 'Code Explorer: a map of your code', etiquette: 'Runs on your computer',
  h1: '“What breaks if I change this function?”',
  chapo: 'Code Explorer builds a map of your code and answers with the names, files and lines to check. You can ask it yourself, or let your coding agent ask.',
  heros: heros({ alt: 'Graph of the callers of find_cycles, five levels deep', racine: 'to change', colonnes: [['8', 'call it directly'], ['6', 'at level 2'], ['23', 'at level 3'], ['17', 'at level 4'], ['3', 'at level 5']], bilan: 'places to check before touching <code>find_cycles</code>, in the source code of Code Explorer itself. This is the real answer of <code>code-explorer impact find_cycles --direction upstream</code>.' }),
  depot: 'github.com/phuetz/code-explorer',
  verso: `<div class="large"><h2>How it works</h2><ol class="etapes"><li>One command reads your files and links functions, imports and calls.</li><li>The map is stored inside your project. Analysis, search and impact need no account and no API key.</li><li>You ask your questions on the command line, or let Claude Code, Codex, Cursor and other agents ask them.</li></ol></div>
<div><h2>Everyday commands</h2><table><tr><td><code>analyze .</code></td><td>Builds the map of the project</td></tr><tr><td><code>query name</code></td><td>Finds a function, a class or a file</td></tr><tr><td><code>context name</code></td><td>Shows who calls it and what it calls</td></tr><tr><td><code>impact name</code></td><td>Shows what a change could affect</td></tr><tr><td><code>status</code></td><td>Tells you whether the map is up to date</td></tr></table></div>
<div><h2>Languages</h2><p>Calls are followed from one file to another in Python, JavaScript, TypeScript, Java, Kotlin, Go, Rust, C, C++, C#, PHP, Ruby and Swift.</p><p>They are followed inside one file in Bash, Scala and SQL. Support for Razor, Terraform, Rattle, COBOL, VB6/VBA and Fortran is partial.</p></div>
<div><h2>Install and connect</h2><p>You need Rust 1.88 or newer and a C/C++ compiler. The second command connects the agents installed on your computer.</p><pre>${install}\n\ncode-explorer mcp-install --detect</pre></div>
<div><h2>Before you adopt it</h2><ul class="pts"><li>The map is an approximation. Some calls are only decided when the program runs, and it can miss them.</li><li>It ages as the code changes. One command updates it, by hand or after every commit.</li><li>Use inside your company is free. Selling it to third parties as a service requires a commercial license.</li></ul></div>`,
  offre: { h2: 'Does anyone still understand your software?', texte: '<p>Agile Up maps your code, finds the risky areas and gives you an audit report with a prioritized action plan. The work is quoted for your case.</p><p><a href="https://www.agile-up.com/en/services/software-modernization">agile-up.com/en/services/software-modernization</a> &nbsp;·&nbsp; <a href="mailto:contact@agile-up.com">contact@agile-up.com</a></p>', qr: 'Code and documentation' },
  pied: '<span>Code Explorer is published by Agile Up, in Vincennes, France. Business Source License 1.1.</span><span>December 2026</span>',
}]
