# Vérité terrain relue à la main, 22 octobre 2026

Les vingt questions VB6/Fortran et leurs ensembles attendus sont ceux de
[`../legacy-2026-10-22/questions.json`](../legacy-2026-10-22/questions.json),
figés avant ce chantier (SHA-256 `90cdabdd19b6963965242bda0792da7ff565467d1edc28fa9d2b509d81aa79dd`).
Aucun attendu ni requête changé. Sources publiques aux SHA de `../legacy-2026-10-22/corpora.json`.
La relecture actuelle confirme les réponses ; elle corrige ci-dessous deux références
imprécises du JSON hérité, sans changer son contenu ni les scores comparatifs.

| Question | Preuve source relue | Attendu |
|---|---|---|
| V01 | `Modules/Main.bas:64` | Main, même fichier |
| V02 | `Modules/Files.bas:338` | FileExists, même fichier |
| V03 | `Classes/pdStringStack.cls:146` | Friend Function GetNumOfStrings |
| V04 | `Forms/MainWindow.frm:2100` | Private Sub Form_Load |
| V05 | `Modules/Files.bas:251` | RequestTempFile |
| V06 | `Modules/Files.bas:311`, définition ligne 301 | FileCopyW appelle InitializeFSO local. Le JSON cite la définition, pas l'appel. |
| V07 | `Modules/Files.bas:311`, type de m_FSO ligne 138 ; `PhotoDemon.vbp:158` | `Classes/pdFSO.cls:345`, FileCopyW |
| V08 | `Modules/Files.bas:260`, `PhotoDemon.vbp:57` | `Modules/OS.bas:1300`, UniqueTempFilename |
| V09 | `Forms/MainWindow.frm:2122`, `PhotoDemon.vbp:4` | ContinueLoadingProgram dans `Modules/Main.bas` (module PDMain) |
| V10 | `Modules/Files.bas:334`, type m_FSO ligne 138, VBP ligne 158 | FileExists dans `Classes/pdFSO.cls`. La ligne 190 du JSON hérité est erronée : elle appartient à IncrementFilename. |
| F01 | `src/quadpack_generic.F90:96` | dqag |
| F02 | même fichier :235 | dqage |
| F03 | même fichier :5590 | dqk21 |
| F04 | même fichier :5031 | dqelg |
| F05 | même fichier :211 | dqag appelle dqage |
| F06 | même fichier :633,2971 | dqagi et dqawfe appellent dqagie |
| F07 | même fichier :361,405–406,1442,1525–1526,2001,2052–2053 | dqage, dqagpe, dqagse appellent dqk21 |
| F08 | même fichier :973,1629,2152,3041,3664 | dqagie, dqagpe, dqagse, dqawfe, dqawoe appellent dqelg |
| F09 | `src/quadpack_double.F90:1` | module quadpack_double |
| F10 | même fichier :7 | inclusion de `src/quadpack_generic.F90` |

Les copies de pdFSO et OS sous `Support/` appartiennent à d'autres VBP : les choisir
serait un faux lien. Un simple « symbole unique dans le dépôt » perd trois réponses
(7/10) ; l'appartenance VBP explicite restitue les trois cibles.

V01–V05 et F01–F04 sont des contrôles de présence filtrés par le chemin attendu.
Ils ne mesurent pas la précision des liens. V06–V10 comptent cinq faits de dépendance ;
F05–F08 et F10 en comptent douze. F09 contrôle une définition sans filtre de chemin.
Ces chiffres ne sont pas une précision générale sur les corpus.

## Ensembles d'appels complets, sans filtre sur la cible

Attendus de `verify.py`, établis en lisant les corps des procédures :

- `Files.FileCopyW` (:310–312) : InitializeFSO local et pdFSO.FileCopyW.
- `Files.RequestTempFile` (:251–265) : OS.UniqueTempFilename. UBound est intrinsèque ; le tableau n'est pas un appel.
- `Files.FileDeleteIfExists` (:332–336) : InitializeFSO local, pdFSO.FileExists et pdFSO.FileDelete.
- `pdStringStack.GetNumOfStrings` (:146–148) : aucun appel.
- `dqag` (:96–221) : dqage (:211) et xerror (:218), mêmes sources génériques.
- `dqk21` (:5590 et suivantes, jusqu'à END SUBROUTINE) : aucun appel statique à une routine du corpus ; `f` est une procédure passée en argument, `abs/min/max` sont intrinsèques.
- LAPACK `DGEMM` : LSAME (:228–229 et validations) et XERBLA (:264).
- LAPACK `DGEMV` : LSAME (validations de TRANS) et XERBLA (:211).

Les quatre sources F77 de LAPACK sont figées par `lapack.json` (commit et SHA-256
par fichier, licence BSD-3-Clause relue). Il s'agit d'un sous-ensemble BLAS réel,
non d'une validation de toute LAPACK. `verify.py` télécharge seulement ces quatre
sources et LICENSE, sans clone ; aucun programme scientifique n'est exécuté.
