#!/usr/bin/env bash
# Indexation des 3 nouveaux outils : 1 première exécution (journal complet, time -v) + 3 répétitions forcées.
R=/tmp/claude-0/ce; O=$R/rapports2/donnees/indexation; T=$O/repetitions.tsv
export DO_NOT_TRACK=1 CODEGRAPH_TELEMETRY=0 CODEGRAPH_NO_UPDATE_CHECK=1 GRAPHICLE_NO_UPDATE_NOTIFIER=1 NO_COLOR=1 PATH=$R/bin:$PATH
CG="node $R/src4/codegraph/dist/bin/codegraph.js"; CBM=$R/src4/codebase-memory-mcp/build/c/codebase-memory-mcp
printf 'outil\tdepot\tessai\tsecondes\trss_max_ko\n' > $T
# cbm_run DEPOT ARGUMENTS_DE_TIME... : cache vidé avant chaque indexation (pas de réutilisation).
cbm_run(){ local repo=$1; shift; rm -rf $R/cbm-cache; CBM_CACHE_DIR=$R/cbm-cache /usr/bin/time "$@" $CBM cli index_repository "{\"repo_path\":\"$R/repos-cbm/$repo\"}"; }
for r in ky ripgrep django; do
  (cd $R/repos-cg/$r && /usr/bin/time -v -o $O/cg-$r.time $CG init . -y > $O/cg-$r.log 2>&1); echo "cg $r rc=$?" >> $O/rc.txt
  cbm_run $r -v -o $O/cbm-$r.time > $O/cbm-$r.log 2>&1; echo "cbm $r rc=$?" >> $O/rc.txt; echo "cbm $r taille_ko=$(du -sk $R/cbm-cache | cut -f1)" >> $O/rc.txt
  /usr/bin/time -v -o $O/gc-$r.time graphicle graph extract $R/repos-gc/$r --code-only > $O/gc-$r.log 2>&1; echo "gc $r rc=$?" >> $O/rc.txt
done
for i in 1 2 3; do for r in ky ripgrep django; do
  (cd $R/repos-cg/$r && /usr/bin/time -f '%e\t%M' -o $R/t.txt $CG index . > /dev/null 2>&1); printf "codegraph\t$r\t$i\t%s\n" "$(cat $R/t.txt)" >> $T
  cbm_run $r -f '%e\t%M' -o $R/t.txt > /dev/null 2>&1; printf "codebase-memory-mcp\t$r\t$i\t%s\n" "$(cat $R/t.txt)" >> $T
  /usr/bin/time -f '%e\t%M' -o $R/t.txt graphicle graph extract $R/repos-gc/$r --code-only --force > /dev/null 2>&1; printf "graphicle\t$r\t$i\t%s\n" "$(cat $R/t.txt)" >> $T
done; done
# Cache final de cbm : les trois projets ensemble, pour les questions.
rm -rf $R/cbm-cache; for r in ky ripgrep django; do CBM_CACHE_DIR=$R/cbm-cache $CBM cli --quiet index_repository "{\"repo_path\":\"$R/repos-cbm/$r\"}" > /dev/null 2>&1; done
echo FIN >> $O/rc.txt
