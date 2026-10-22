# Phase 1 : une commande principale + une secondaire par outil et par question (noms nus).
import json
VT = json.load(open("/tmp/claude-0/ce/rapports/donnees/verite-terrain.json"))
names = {"K-L1": "isRetryMarker", "K-L2": "limitResponseSize", "K-L3": "HTTPError", "R-L1": "jaccard_index",
         "R-L2": "search_reader", "R-L3": "eprint_nothing_searched", "D-L1": "validate_host", "D-L2": "salted_hmac",
         "D-L3": "CsrfViewMiddleware", "D-L4": "escape_leading_slashes"}
plan = []
for q in VT["questions"]:
    d, i, t = q["depot"], q["id"], q["type"]
    if t in ("appelants", "impact"):
        x = q["cible"]
        plan += [dict(id=i, depot=d, outil="code-explorer", etiquette="principale", args=["impact", x, "--direction", "upstream"]),
                 dict(id=i, depot=d, outil="code-explorer", etiquette="secondaire", args=["context", x]),
                 dict(id=i, depot=d, outil="graphify", etiquette="principale", args=["affected", x]),
                 dict(id=i, depot=d, outil="graphify", etiquette="secondaire", args=["explain", x])]
    elif t == "chemin":
        a, b = q["source"].split(".")[-1], q["destination"]
        plan += [dict(id=i, depot=d, outil="graphify", etiquette="principale", args=["path", a, b])]
    else:
        x = names[i]
        plan += [dict(id=i, depot=d, outil="code-explorer", etiquette="principale", args=["context", x]),
                 dict(id=i, depot=d, outil="code-explorer", etiquette="secondaire", args=["query", x, "--limit", "5"]),
                 dict(id=i, depot=d, outil="graphify", etiquette="principale", args=["explain", x]),
                 dict(id=i, depot=d, outil="graphify", etiquette="secondaire", args=["query", x])]
json.dump(plan, open("/tmp/claude-0/ce/rapports/donnees/plan-phase1.json", "w"), ensure_ascii=False, indent=1)
print(len(plan))
