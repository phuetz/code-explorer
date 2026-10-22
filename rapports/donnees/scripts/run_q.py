# Exécute un plan de commandes (JSON) et enregistre sortie brute + métriques.
# Usage : python3 -I run_q.py plan.json
import json, os, subprocess, sys, time
R = "/tmp/claude-0/ce"; OUT = f"{R}/rapports/donnees"
CE = "/home/user/code-explorer/target/release/code-explorer"; GF = f"{R}/venv-graphify/bin/graphify"
env = dict(os.environ, LD_LIBRARY_PATH=f"{R}/ort/lib", NO_COLOR="1")
plan = json.load(open(sys.argv[1]))
met = open(f"{OUT}/metriques.tsv", "a")
for p in plan:
    tool, repo, args = p["outil"], p["depot"], p["args"]
    exe = CE if tool == "code-explorer" else GF
    cwd = f"{R}/repos-{'ce' if tool == 'code-explorer' else 'gf'}/{repo}"
    t0 = time.perf_counter()
    r = subprocess.run([exe] + args, cwd=cwd, env=env, capture_output=True, text=True, timeout=300)
    dt = time.perf_counter() - t0
    out = r.stdout + (("\n[stderr]\n" + r.stderr) if r.stderr.strip() else "")
    name = f"{p['id']}--{tool}--{p['etiquette']}.txt"
    with open(f"{OUT}/brut/{name}", "w") as f:
        f.write(f"$ (cd {cwd.replace(R, '$BANC')} && {os.path.basename(exe)} {' '.join(json.dumps(a) if ' ' in a or not a else a for a in args)})\n# code={r.returncode} durée={dt:.3f}s\n{out}")
    met.write(f"{p['id']}\t{tool}\t{p['etiquette']}\t{r.returncode}\t{dt:.3f}\t{len(r.stdout)}\t{round(len(r.stdout)/4)}\n")
    print(f"{p['id']:6} {tool:13} {p['etiquette']:12} rc={r.returncode} {dt:6.2f}s {len(r.stdout):7}c")
