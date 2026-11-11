# Mesure historique Django — 2026-10-30

Cette observation n’est pas une mesure de la candidate courante.

| Dépôt | Fichiers | Durée |
|---|---:|---:|
| [django](https://github.com/django/django) | 2,863 | 22.48 s |

Commande historique : `code-explorer analyze <django-copy> --force --skip-git`.
Machine partagée, binaire release. Une observation antérieure donnait 1,251.9 s
dans la seule phase `calls`, sous contention. Les versions et charges différaient ;
ces observations ne démontrent pas un facteur d’accélération. Le corpus n’est pas
fourni ici : utiliser le banc épinglé des appelants pour une reproduction autonome.
