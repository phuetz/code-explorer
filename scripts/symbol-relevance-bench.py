#!/usr/bin/env python3
"""Banc CLI local et déterministe : aucun modèle, réseau ou compte requis."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "scripts/fixtures/symbol-relevance"
ROW = re.compile(r"^(.+?)(?::\d+(?:-\d+)?)?\s+\[([^]]+)\]\s+(\S+)\s+\|", re.M)
KARTS_CASES = [
    {"query": query, "expected": [["physics.js", "Property", "driftGrip"]]}
    for query in ("driftGrip", "drift_grip", "drift grip")
] + [
    {"query": "driftBoost", "expected": [["physics.js", "Property", "driftBoost"]]},
    {"query": "DEFAULT_TUNING", "expected": [["physics.js", "Const", "DEFAULT_TUNING"]]},
    {"query": "toggleAutopilot", "expected": [["main.js", "Function", "toggleAutopilot"]]},
]


def identities(output):
    """Identité par fichier/type/nom ; les lignes restent dans la preuve brute."""
    return [(path.replace("\\", "/"), label.strip(), name)
            for path, label, name in ROW.findall(output)]


def evaluate(case, found, k):
    found = found[:k]
    expected = {tuple(value) for value in case["expected"]}
    relevant_ranks = [i for i, value in enumerate(found, 1) if value in expected]
    missing = sorted(expected - set(found))
    unexpected = sorted(set(found) & {tuple(v) for v in case.get("forbidden", [])})
    first_ok = "first" not in case or bool(found and found[0] == tuple(case["first"]))
    negative_ok = bool(expected) or not found
    return {**case, "found": found, "missing": missing, "forbidden_found": unexpected,
            "first_ok": first_ok, "negative_ok": negative_ok,
            "recall": len(expected & set(found)) / len(expected) if expected else None,
            "reciprocal_rank": 1 / relevant_ranks[0] if relevant_ranks else 0,
            "passed": not missing and not unexpected and first_ok and negative_ok}


def metrics(rows, k):
    positives = [row for row in rows if row["expected"]]
    negatives = [row for row in rows if not row["expected"]]
    count = len(positives)
    expected = sum(len(row["expected"]) for row in positives)
    return {"positive_queries": count, "negative_queries": len(negatives),
            "expected_identities": expected,
            "hit@1": sum(row["reciprocal_rank"] == 1 for row in positives) / count if count else None,
            f"hit@{k}": sum(row["reciprocal_rank"] > 0 for row in positives) / count if count else None,
            f"macro_recall@{k}": sum(row["recall"] for row in positives) / count if count else None,
            f"micro_recall@{k}": (expected - sum(len(row["missing"]) for row in positives)) / expected if expected else None,
            f"mrr@{k}": sum(row["reciprocal_rank"] for row in positives) / count if count else None,
            "negative_passed": sum(row["negative_ok"] for row in negatives),
            "cases_passed": sum(row["passed"] for row in rows), "cases_total": len(rows)}


def run(command, cwd, env):
    result = subprocess.run([str(arg) for arg in command], cwd=cwd, env=env,
                            capture_output=True, text=True, encoding="utf-8", timeout=180)
    proof = {"command": [str(arg) for arg in command], "exit_code": result.returncode,
             "stdout": result.stdout, "stderr": result.stderr}
    if result.returncode:
        raise RuntimeError(json.dumps(proof, ensure_ascii=False))
    return proof


def measure(binary, corpus, cases, env, k):
    analysis = run([binary, "analyze", corpus, "--skip-git"], corpus, env)
    rows = []
    for case in cases:
        proof = run([binary, "query", case["query"], "--repo", corpus,
                     "--limit", k, "--compact"], corpus, env)
        found = identities(proof["stdout"])
        # Fail closed if the CLI format changes; an unparsed answer is not a miss.
        if not found and "No results for '" not in proof["stdout"]:
            raise RuntimeError(f"Sortie CLI non reconnue : {proof}")
        rows.append({**evaluate(case, found, k), "proof": proof})
    return {"analysis": analysis, "metrics": metrics(rows, k), "cases": rows}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--work-dir", type=Path, default=ROOT / "_qa")
    parser.add_argument("--karts-archive", type=Path, help="Tar produit par git archive d9f5cf9 (facultatif)")
    parser.add_argument("--require-perfect", action="store_true")
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    args.work_dir.mkdir(parents=True, exist_ok=True)
    if args.output.exists():
        parser.error("Le rapport existe déjà ; choisir un nouveau --output")
    env = os.environ.copy()
    with tempfile.TemporaryDirectory(prefix="symbol-relevance-", dir=args.work_dir) as temp:
        work = Path(temp).resolve()
        home = work / "home"
        home.mkdir()
        env.update(HOME=str(home), USERPROFILE=str(home), CODE_EXPLORER_HOME=str(home / "explorer"),
                   NO_COLOR="1", RAYON_NUM_THREADS="2")
        synthetic = work / "synthetic"
        shutil.copytree(FIXTURE, synthetic, ignore=shutil.ignore_patterns("cases.json"))
        cases = json.loads((FIXTURE / "cases.json").read_text(encoding="utf-8"))
        report = {"binary": str(binary), "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
                  "version": run([binary, "--version"], work, env)["stdout"].strip(),
                  "k": 5, "synthetic": measure(binary, synthetic, cases, env, 5)}
        if args.karts_archive:
            archive = args.karts_archive.resolve(strict=True)
            corpus = work / "karts"
            corpus.mkdir()
            with tarfile.open(archive) as tar:
                tar.extractall(corpus, filter="data")
            report["karts_archive_sha256"] = hashlib.sha256(archive.read_bytes()).hexdigest()
            report["karts"] = measure(binary, corpus, KARTS_CASES, env, 5)
        args.output.parent.mkdir(parents=True, exist_ok=True)
        with args.output.open("x", encoding="utf-8") as out:
            json.dump(report, out, ensure_ascii=False, indent=2)
            out.write("\n")
        summaries = {name: report[name]["metrics"] for name in ("synthetic", "karts") if name in report}
        print(json.dumps(summaries, ensure_ascii=False, indent=2))
        return int(args.require_perfect and any(m["cases_passed"] != m["cases_total"] for m in summaries.values()))


if __name__ == "__main__":
    raise SystemExit(main())
