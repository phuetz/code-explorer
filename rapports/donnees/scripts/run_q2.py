# Exécuteur du banc étendu : même format que run_q.py (sortie brute + ligne de métriques).
# Usage : python3 -I run_q2.py plan.json
import json, os, subprocess, sys, time
R = "/tmp/claude-0/ce"; OUT = f"{R}/rapports2/donnees"; S = f"{R}/src4"
BASE = dict(os.environ, NO_COLOR="1", DO_NOT_TRACK="1", CODEGRAPH_TELEMETRY="0", CODEGRAPH_NO_UPDATE_CHECK="1",
            GRAPHICLE_NO_UPDATE_NOTIFIER="1", CBM_CACHE_DIR=f"{R}/cbm-cache")
TOOLS = {
 "codegraph": (["node", f"{S}/codegraph/dist/bin/codegraph.js"], "cg"),
 "codebase-memory-mcp": ([f"{S}/codebase-memory-mcp/build/c/codebase-memory-mcp", "cli", "--quiet"], "cbm"),
 "graphicle": ([f"{R}/bin/graphicle"], "gc"),
}
def project(repo): return f"tmp-claude-0-ce-repos-cbm-{repo}"
def run(p, met):
    exe, key = TOOLS[p["outil"]]; cwd = f"{R}/repos-{key}/{p['depot']}"
    args = [a.replace("@PROJET@", project(p["depot"])) for a in p["args"]]
    t0 = time.perf_counter()
    r = subprocess.run(exe + args, cwd=cwd, env=BASE, capture_output=True, text=True, timeout=600)
    dt = time.perf_counter() - t0
    name = f"{p['id']}--{p['outil']}--{p['etiquette']}.txt"
    shown = " ".join(json.dumps(a) if (" " in a or "{" in a) else a for a in args)
    with open(f"{OUT}/brut/{name}", "w") as f:
        f.write(f"$ (cd {cwd.replace(R, '$BANC')} && {os.path.basename(exe[-1] if p['outil'] != 'codebase-memory-mcp' else exe[0])} {'cli --quiet ' if p['outil'] == 'codebase-memory-mcp' else ''}{shown})\n# code={r.returncode} durée={dt:.3f}s\n{r.stdout}" + (f"\n[stderr]\n{r.stderr}" if r.stderr.strip() else ""))
    met.write(f"{p['id']}\t{p['outil']}\t{p['etiquette']}\t{r.returncode}\t{dt:.3f}\t{len(r.stdout)}\t{round(len(r.stdout)/4)}\n")
    print(f"{p['id']:6} {p['outil']:20} {p['etiquette']:10} rc={r.returncode} {dt:6.2f}s {len(r.stdout):7}c", flush=True)
    return r
if __name__ == "__main__":
    with open(f"{OUT}/metriques.tsv", "a") as met:
        for p in json.load(open(sys.argv[1])): run(p, met)
