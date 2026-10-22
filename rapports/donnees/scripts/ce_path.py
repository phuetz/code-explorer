# Chemin d'appel avec la CLI de Code Explorer : son `cypher` ne fait qu'un saut (ni *1..n, ni p=, ni shortestPath),
# donc parcours en largeur par requêtes successives, comme le ferait un agent. Chaque appel est journalisé.
# Usage : python3 -I ce_path.py ID DEPOT ID_SOURCE NOM_DEST FICHIER_DEST
import json, os, subprocess, sys, time
qid, repo, src, dname, dfile = sys.argv[1:6]
R = "/tmp/claude-0/ce"; CE = "/home/user/code-explorer/target/release/code-explorer"
env = dict(os.environ, LD_LIBRARY_PATH=f"{R}/ort/lib", NO_COLOR="1")
cwd = f"{R}/repos-ce/{repo}"; log = []; calls = 0; chars = 0; t0 = time.perf_counter()
def cy(q):
    global calls, chars
    r = subprocess.run([CE, "cypher", q], cwd=cwd, env=env, capture_output=True, text=True)
    calls += 1; chars += len(r.stdout); log.append(f"$ code-explorer cypher {json.dumps(q)}\n{r.stdout}{r.stderr[:300]}")
    s = r.stdout
    return json.loads(s[s.index("["):]) if "[" in s else []
parent = {src: None}; frontier = [src]; found = None
for depth in range(1, 9):
    nxt = []
    for nid in frontier:
        if calls >= 300: break
        for row in cy(f"MATCH (a)-[:CALLS]->(b) WHERE a.id = '{nid}' RETURN b.id, b.name, b.filePath"):
            b = row.get("b.id")
            if not b or b in parent: continue
            parent[b] = nid; nxt.append(b)
            if row.get("b.name") == dname and row.get("b.filePath") == dfile: found = b; break
        if found: break
    if found or not nxt or calls >= 300: break
    frontier = nxt
dt = time.perf_counter() - t0
path = []
n = found
while n: path.append(n); n = parent[n]
res = {"id": qid, "trouve": bool(found), "chemin": path[::-1], "appels_cypher": calls, "noeuds_visites": len(parent),
       "secondes": round(dt, 3), "caracteres": chars, "jetons_approx": round(chars / 4)}
out = f"{R}/rapports/donnees/brut/{qid}--code-explorer--principale.txt"
open(out, "w").write(f"# BFS par cypher (1 saut) depuis {src} vers {dname} ({dfile})\n# résultat : {json.dumps(res, ensure_ascii=False)}\n\n" + "\n".join(log))
open(f"{R}/rapports/donnees/metriques.tsv", "a").write(f"{qid}\tcode-explorer\tprincipale\t{0 if found else 1}\t{dt:.3f}\t{chars}\t{round(chars/4)}\n")
print(json.dumps(res, ensure_ascii=False))
