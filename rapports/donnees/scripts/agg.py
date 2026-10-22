# Agrège notation.json + metriques.tsv (principale + relances ; la secondaire est exclue) par type de question.
import json, csv, statistics as st, collections
D = "/tmp/claude-0/ce/rapports/donnees"
vt = {q["id"]: q for q in json.load(open(f"{D}/verite-terrain.json"))["questions"]}
sc = json.load(open(f"{D}/notation.json"))["scores"]
cost = collections.defaultdict(lambda: [0.0, 0, 0])
for r in csv.DictReader(open(f"{D}/metriques.tsv"), delimiter="\t"):
    if r["etiquette"] == "secondaire": continue
    c = cost[(r["id"], r["outil"])]; c[0] += float(r["secondes"]); c[1] += int(r["jetons_approx"]); c[2] += 1
groups = {"appelants/impact": ("appelants", "impact"), "chemin": ("chemin",), "local": ("local",)}
rows = []
for g, types in groups.items():
    ids = [i for i, q in vt.items() if q["type"] in types]
    for t in ("code-explorer", "graphify"):
        s = sum(sc[i][t] for i in ids)
        secs = [cost[(i, t)][0] for i in ids]; tok = [cost[(i, t)][1] for i in ids]; calls = sum(cost[(i, t)][2] for i in ids)
        extra = ""
        if g == "chemin" and t == "code-explorer":
            calls = sum(json.loads(open(f"{D}/brut/{i}--code-explorer--principale.txt").readline() and open(f"{D}/brut/{i}--code-explorer--principale.txt").read().split("# résultat : ")[1].split("\n")[0])["appels_cypher"] for i in ids)
        if g == "local":
            extra = f" ; juste au 1er coup {sum(1 for i in ids if sc[i].get('premier_coup_' + ('ce' if t=='code-explorer' else 'gf')))}/10"
        rows.append((g, t, round(s, 2), len(ids), round(sum(secs), 1), round(st.median(secs), 2), sum(tok), round(st.median(tok)), calls, extra))
for r in rows: print("\t".join(map(str, r)))
per_repo = collections.defaultdict(float)
for i, q in vt.items():
    for t in ("code-explorer", "graphify"): per_repo[(q["depot"], t)] += sc[i][t]
print(dict(per_repo))
