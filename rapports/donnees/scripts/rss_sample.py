# Pic de RSS (somme de tous les processus dont l'exécutable contient MOTIF), échantillonné à 5 Hz pendant CMD.
# Usage : python3 -I rss_sample.py MOTIF -- CMD...
import os, subprocess, sys, time
pat = sys.argv[1]; cmd = sys.argv[sys.argv.index("--") + 1:]
def rss():
    tot = 0
    for p in os.listdir("/proc"):
        if not p.isdigit(): continue
        try:
            if pat in os.readlink(f"/proc/{p}/exe"):
                for l in open(f"/proc/{p}/status"):
                    if l.startswith("VmRSS:"): tot += int(l.split()[1])
        except OSError: pass
    return tot
t0 = time.perf_counter(); pr = subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); peak = 0
while pr.poll() is None: peak = max(peak, rss()); time.sleep(0.2)
time.sleep(0.5); after = rss()
for _ in range(50):
    peak = max(peak, after)
    if after == 0: break
    time.sleep(0.2); after = rss()
print(f"{time.perf_counter()-t0:.2f}\t{peak}\t{pr.returncode}\tprocessus_restants_ko={after}")
