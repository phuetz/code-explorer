# Chemin d'appel avec codebase-memory-mcp : son Cypher accepte les motifs à k sauts avec nœuds
# intermédiaires (pas les variables de chemin) ; approfondissement k = 1..8, une requête par k.
# Usage : python3 -I cbm_path.py ID DEPOT NOM_SRC FICHIER_SRC NOM_DEST FICHIER_DEST
import json, os, subprocess, sys, time
qid, repo, sn, sf, dn, df = sys.argv[1:7]
R = "/tmp/claude-0/ce"; BIN = f"{R}/src4/codebase-memory-mcp/build/c/codebase-memory-mcp"
env = dict(os.environ, CBM_CACHE_DIR=f"{R}/cbm-cache", NO_COLOR="1"); P = f"tmp-claude-0-ce-repos-cbm-{repo}"
log = []; calls = chars = 0; t0 = time.perf_counter(); found = None
for k in range(1, 9):
    mids = [f"(x{i})" for i in range(1, k)]
    pat = "-[:CALLS]->".join([f"(a {{name:'{sn}', file_path:'{sf}'}})"] + mids + [f"(b {{name:'{dn}', file_path:'{df}'}})"])
    ret = ", ".join(["a.qualified_name"] + [f"x{i}.qualified_name" for i in range(1, k)] + ["b.qualified_name"])
    q = f"MATCH {pat} RETURN {ret} LIMIT 1"
    r = subprocess.run([BIN, "cli", "--quiet", "query_graph", json.dumps({"project": P, "query": q})], env=env, capture_output=True, text=True)
    calls += 1; chars += len(r.stdout); log.append(f"$ codebase-memory-mcp cli --quiet query_graph {json.dumps(json.dumps({'project': P, 'query': q}))}\n{r.stdout}{r.stderr[:300]}")
    if "rows: 0" not in r.stdout and "rows:" in r.stdout:
        found = r.stdout.splitlines()[1].strip(); break
dt = time.perf_counter() - t0
res = {"id": qid, "trouve": bool(found), "chemin": found, "requetes": calls, "secondes": round(dt, 3), "caracteres": chars, "jetons_approx": round(chars / 4)}
open(f"{R}/rapports2/donnees/brut/{qid}--codebase-memory-mcp--principale.txt", "w").write(f"# Approfondissement k=1..8 par query_graph, de {sn} ({sf}) vers {dn} ({df})\n# résultat : {json.dumps(res, ensure_ascii=False)}\n\n" + "\n".join(log))
open(f"{R}/rapports2/donnees/metriques.tsv", "a").write(f"{qid}\tcodebase-memory-mcp\tprincipale\t{0 if found else 1}\t{dt:.3f}\t{chars}\t{round(chars/4)}\n")
print(json.dumps(res, ensure_ascii=False))
