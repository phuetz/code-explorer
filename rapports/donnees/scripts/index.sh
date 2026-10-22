#!/usr/bin/env bash
# Indexe chaque dépôt avec chaque outil, en séquence ; /usr/bin/time -v pour le temps et la mémoire max.
export LD_LIBRARY_PATH=/tmp/claude-0/ce/ort/lib
CE=/home/user/code-explorer/target/release/code-explorer; GF=/tmp/claude-0/ce/venv-graphify/bin/graphify
O=/tmp/claude-0/ce/rapports/donnees/indexation; R=/tmp/claude-0/ce
for r in ky ripgrep django; do
  /usr/bin/time -v -o $O/ce-$r.time $CE analyze --force $R/repos-ce/$r > $O/ce-$r.log 2>&1; echo "ce $r rc=$?" >> $O/rc.txt
  /usr/bin/time -v -o $O/gf-$r.time $GF extract $R/repos-gf/$r --code-only > $O/gf-$r.log 2>&1; echo "gf $r rc=$?" >> $O/rc.txt
done
echo FIN >> $O/rc.txt
