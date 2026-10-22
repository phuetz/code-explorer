#!/usr/bin/env bash
# 3 répétitions supplémentaires de chaque indexation (forcée, sans cache) ; une ligne TSV par mesure.
export LD_LIBRARY_PATH=/tmp/claude-0/ce/ort/lib
CE=/home/user/code-explorer/target/release/code-explorer; GF=/tmp/claude-0/ce/venv-graphify/bin/graphify
O=/tmp/claude-0/ce/rapports/donnees/indexation; R=/tmp/claude-0/ce; T=$O/repetitions.tsv; printf 'outil\tdepot\tessai\tsecondes\trss_max_ko\n' > $T
for i in 1 2 3; do for r in ky ripgrep django; do
  /usr/bin/time -f '%e\t%M' -o /tmp/claude-0/ce/t.txt $CE analyze --force $R/repos-ce/$r > /dev/null 2>&1; printf "code-explorer\t$r\t$i\t%s\n" "$(cat /tmp/claude-0/ce/t.txt)" >> $T
  /usr/bin/time -f '%e\t%M' -o /tmp/claude-0/ce/t.txt $GF extract $R/repos-gf/$r --code-only --force > /dev/null 2>&1; printf "graphify\t$r\t$i\t%s\n" "$(cat /tmp/claude-0/ce/t.txt)" >> $T
done; done; echo FIN >> $T
