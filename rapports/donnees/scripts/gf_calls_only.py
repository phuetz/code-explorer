# Hors barème : le graph.json de graphify contient-il le chemin d'appel attendu si l'on ne suit que les arêtes `calls` ?
import json, sys, collections
cases = [("ky","source_index_createrequest","getBodySize","source/utils/body.ts","K-P1"),
 ("ky","source_core_ky_ky_create","getRetryTimingHeader","source/core/retry-timing.ts","K-P2"),
 ("ripgrep","crates_core_main_main","args","crates/core/flags/config.rs","R-P1"),
 ("ripgrep","crates_core_main_run","search_path","crates/core/search.rs","R-P2"),
 ("ripgrep","crates_core_main_files_parallel","build","crates/core/haystack.rs","R-P3"),
 ("django","django_contrib_auth_init_login","get_random_string","django/utils/crypto.py","D-P1"),
 ("django","django_core_signing_dumps","salted_hmac","django/utils/crypto.py","D-P4")]
for repo, src, dn, df, qid in cases:
    g = json.load(open(f"/tmp/claude-0/ce/repos-gf/{repo}/graphify-out/graph.json"))
    nodes = {n["id"]: n for n in g["nodes"]}
    links = g.get("links") or g.get("edges")
    adj = collections.defaultdict(list)
    for e in links:
        if e.get("relation") == "calls": adj[e["source"]].append(e["target"])
    if src not in nodes: print(qid, "source absente", src); continue
    par = {src: None}; q = collections.deque([src]); hit = None
    while q and not hit:
        u = q.popleft()
        for v in adj[u]:
            if v in par: continue
            par[v] = u; q.append(v)
            lab = nodes[v].get("label", ""); sf = nodes[v].get("source_file", "")
            if lab.strip(".").replace("()", "") == dn and sf.endswith(df): hit = v; break
    path = []
    while hit: path.append(nodes[hit].get("label")); hit = par[hit]
    print(qid, "->", " → ".join(path[::-1]) if path else "aucun chemin `calls`")
