# Phase 1 du banc étendu : mêmes 30 questions, noms nus, commande principale (+ secondaire) fixée a priori.
import json
VT = json.load(open("/tmp/claude-0/ce/rapports/donnees/verite-terrain.json"))
loc = {"K-L1": "isRetryMarker", "K-L2": "limitResponseSize", "K-L3": "HTTPError", "R-L1": "jaccard_index",
       "R-L2": "search_reader", "R-L3": "eprint_nothing_searched", "D-L1": "validate_host", "D-L2": "salted_hmac",
       "D-L3": "CsrfViewMiddleware", "D-L4": "escape_leading_slashes"}
cbm = lambda tool, **kw: [tool, json.dumps(dict(project="@PROJET@", **kw))]
plan = []
def add(i, d, t, lab, args): plan.append(dict(id=i, depot=d, outil=t, etiquette=lab, args=args))
for q in VT["questions"]:
    d, i, t = q["depot"], q["id"], q["type"]
    if t in ("appelants", "impact"):
        x = q["cible"]
        add(i, d, "codegraph", "principale", ["impact", x]); add(i, d, "codegraph", "secondaire", ["callers", x])
        add(i, d, "codebase-memory-mcp", "principale", cbm("trace_path", function_name=x, direction="inbound", depth=3))
        add(i, d, "graphicle", "principale", ["graph", "affected", x]); add(i, d, "graphicle", "secondaire", ["graph", "explain", x])
    elif t == "chemin":
        a, b = q["source"].split(".")[-1], q["destination"]
        add(i, d, "codegraph", "principale", ["explore", a, b])
        add(i, d, "graphicle", "principale", ["graph", "path", a, b])
        # codebase-memory-mcp : cbm_path.py (approfondissement), lancé à part.
    else:
        x = loc[i]
        add(i, d, "codegraph", "principale", ["node", x]); add(i, d, "codegraph", "secondaire", ["query", x])
        add(i, d, "codebase-memory-mcp", "principale", cbm("search_graph", name_pattern=x))
        add(i, d, "graphicle", "principale", ["graph", "explain", x])
json.dump(plan, open("/tmp/claude-0/ce/rapports2/donnees/plan-phase1.json", "w"), ensure_ascii=False, indent=1)
print(len(plan))
