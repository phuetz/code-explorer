# Tableau des 6 outils : score, trompeurs, coût (appels, secondes, jetons ≈ caractères/4) par type.
import json, csv, statistics as st, collections
D = "/tmp/claude-0/ce/rapports2/donnees"
vt = {q["id"]: q for q in json.load(open("/tmp/claude-0/ce/rapports/donnees/verite-terrain.json"))["questions"]}
old = json.load(open(f"{D}/notation-ce-graphify.json"))["scores"]; new = json.load(open(f"{D}/notation-nouveaux.json"))
sc = {i: {**old[i], **{k: v for k, v in new["scores"][i].items() if k in ("codegraph", "codebase-memory-mcp", "graphicle")}} for i in vt}
first = {i: {"code-explorer": old[i].get("premier_coup_ce"), "graphify": old[i].get("premier_coup_gf"), **new["scores"][i].get("premier_coup", {})} for i in vt}
tromp = collections.Counter()
for i in vt:
    for t in new["scores"][i].get("trompeur", []): tromp[t] += 1
for t, l in new["trompeurs_anciens"].items(): tromp[t] += len(l)
cost = collections.defaultdict(lambda: [0.0, 0, 0])
def load(path, ce_path_calls=None):
    for r in csv.DictReader(open(path), delimiter="\t"):
        if r["etiquette"] == "secondaire": continue
        c = cost[(r["id"], r["outil"])]; c[0] += float(r["secondes"]); c[1] += int(r["jetons_approx"]); c[2] += 1
load(f"{D}/metriques-ce-graphify.tsv"); load(f"{D}/metriques.tsv")
# Appels réels des parcours de chemin (CE : requêtes cypher ; cbm : requêtes query_graph).
import re, glob
for f in glob.glob("/tmp/claude-0/ce/rapports/donnees/brut/*-P*--code-explorer--principale.txt"):
    i = f.split("/")[-1].split("--")[0]; cost[(i, "code-explorer")][2] = json.loads(open(f).read().split("# résultat : ")[1].split("\n")[0])["appels_cypher"]
for f in glob.glob(f"{D}/brut/*-P*--codebase-memory-mcp--principale.txt"):
    i = f.split("/")[-1].split("--")[0]; cost[(i, "codebase-memory-mcp")][2] = json.loads(open(f).read().split("# résultat : ")[1].split("\n")[0])["requetes"]
tools = ["code-explorer", "graphify", "codegraph", "codebase-memory-mcp", "graphicle"]
groups = {"appelants/impact": ("appelants", "impact"), "chemin": ("chemin",), "local": ("local",)}
out = {}
for g, ty in groups.items():
    ids = [i for i, q in vt.items() if q["type"] in ty]
    for t in tools:
        out[(g, t)] = dict(score=round(sum(sc[i][t] for i in ids), 2), appels=sum(cost[(i, t)][2] for i in ids),
            secondes=round(sum(cost[(i, t)][0] for i in ids), 1), sec_med=round(st.median(cost[(i, t)][0] for i in ids), 2),
            jetons=sum(cost[(i, t)][1] for i in ids), jet_med=round(st.median(cost[(i, t)][1] for i in ids)),
            premier=(sum(1 for i in ids if first[i].get(t)) if g == "local" else None), trompeurs=(tromp[t] if g == "chemin" else None))
for k, v in out.items(): print(k[0], "|", k[1], "|", v)
per_repo = collections.defaultdict(float)
for i, q in vt.items():
    for t in tools: per_repo[(q["depot"], t)] += sc[i][t]
print({f"{a}/{b}": round(v, 2) for (a, b), v in per_repo.items()})
print("total", {t: round(sum(sc[i][t] for i in vt), 2) for t in tools})
json.dump({f"{a}|{b}": v for (a, b), v in out.items()}, open(f"{D}/agregats-6-outils.json", "w"), ensure_ascii=False, indent=1)
