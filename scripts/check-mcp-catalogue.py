#!/usr/bin/env python3
"""Contrat MCP stdio et budget fixe des schémas, sans agent ni modèle.

Sérialisation : objet result de tools/list, clés triées, JSON UTF-8 compact,
ensure_ascii=False, sans saut final. Tokenizer approché utf8-4-v1 : découpage
du flux UTF-8 en blocs de quatre octets (dernier bloc éventuellement court).
Ce proxy déterministe ne mesure ni les tokens d'un fournisseur ni son enveloppe.
Toutes les écritures des outils ont lieu dans une fixture supprimée à la sortie.
"""
import argparse
import hashlib
import json
import os
import pwd
from pathlib import Path
import subprocess
import tempfile


PROFILES = {
    "essential": ([], 8),
    "essential-sfd": (["--sfd-tools"], 11),
    "full": (["--all-tools"], 28),
    "full-sfd": (["--all-tools", "--sfd-tools"], 31),
}
ARGUMENTS = {
    "list_repos": {},
    "query": {"query": "route"},
    "context": {"name": "route"},
    "impact": {"target": "route"},
    "path": {"from": "route", "to": "route"},
    "detect_changes": {},
    "rename": {"target": "route", "new_name": "renamed_route", "dry_run": True},
    "cypher": {"query": "MATCH (n:Function) RETURN n.name LIMIT 1"},
    "hotspots": {}, "coupling": {}, "ownership": {}, "coverage": {},
    "diagram": {"target": "route"}, "report": {}, "search_processes": {},
    "analyze_execution_trace": {"trace_file": "trace.json"},
    "search_code": {"query": "route"},
    "read_file": {"path": "api.py", "start_line": 1, "end_line": 5},
    "get_insights": {"symbol": "route"},
    "save_memory": {"fact": "Fixture MCP uniquement.", "scope": "project"},
    "find_cycles": {}, "find_similar_code": {}, "list_todos": {},
    "get_complexity": {}, "list_endpoints": {}, "list_db_tables": {},
    "list_env_vars": {},
    "get_endpoint_handler": {"route": "/health", "method": "GET"},
    "list_sfd_pages": {},
    "write_sfd_draft": {"page": "contrat.md", "content": "# Contrat MCP\n"},
    "validate_sfd": {},
}


def serialize(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True,
                      separators=(",", ":")).encode("utf-8")


def rpc(binary, flags, root, env, requests, output):
    command = [str(binary), "mcp", *flags]
    messages = [{"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {}}]
    messages.extend(requests)
    result = subprocess.run(command, cwd=root, env=env,
                            input=b"\n".join(map(serialize, messages)) + b"\n",
                            capture_output=True, timeout=60)
    output.with_suffix(".stdout.jsonl").write_bytes(result.stdout)
    output.with_suffix(".stderr.log").write_bytes(result.stderr)
    if result.returncode:
        raise RuntimeError(f"MCP échoué : {command}, code {result.returncode}")
    responses = [json.loads(line) for line in result.stdout.splitlines()]
    if [response.get("id") for response in responses] != [m["id"] for m in messages]:
        raise AssertionError(f"Réponses MCP manquantes ou désordonnées : {output}")
    return responses[1:]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    binary, output = args.binary.resolve(), args.output.resolve()
    if Path(os.environ["HOME"]).resolve() == Path(pwd.getpwuid(os.getuid()).pw_dir).resolve():
        parser.error("HOME isolé requis")
    output.mkdir(parents=True, exist_ok=True)
    summary = {"binary": str(binary), "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
               "tokenizer": "utf8-4-v1: ceil(len(compact_sorted_utf8_json) / 4)",
               "scope": "tools/list result only; no provider envelope", "profiles": {}}
    failures = []
    with tempfile.TemporaryDirectory(prefix="ce-mcp-catalogue-", dir="/dev/shm") as folder:
        root = Path(folder)
        env = os.environ.copy()
        env["CODE_EXPLORER_HOME"] = str(root / "registry")
        (root / "api.py").write_text(
            "from flask import Flask\napp = Flask(__name__)\n\n"
            "@app.route('/health', methods=['GET'])\ndef route():\n    return 'ok'\n")
        (root / "trace.json").write_text('[{"method":"route"}]\n')
        for command in [
            ["git", "init", "--quiet"],
            ["git", "add", "--", "api.py"],
            ["git", "-c", "user.name=Test MCP", "-c", "user.email=mcp@example.invalid",
             "-c", "commit.gpgsign=false", "commit", "--quiet", "-m", "Fixture MCP"],
            [str(binary), "analyze", ".", "--skip-git"],
        ]:
            result = subprocess.run(command, cwd=root, env=env, capture_output=True, timeout=60)
            with (output / "fixture.log").open("ab") as log:
                log.write(serialize(command) + b"\n" + result.stdout + result.stderr)
            if result.returncode:
                raise RuntimeError(f"Fixture échouée : {command}")
        for profile, (flags, count) in PROFILES.items():
            listing = {"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}
            catalogue = rpc(binary, flags, root, env, [listing], output / f"{profile}-list")[0]["result"]
            schemas = serialize(catalogue)
            (output / f"{profile}.json").write_bytes(schemas)
            tools = catalogue["tools"]
            names = [tool["name"] for tool in tools]
            if len(names) != count or len(set(names)) != count:
                failures.append(f"{profile}: attendu {count} noms uniques, reçu {names}")
            requests = [listing]
            # Un nom nouvellement publié sans cas d'appel explicite fait échouer la sonde.
            for index, name in enumerate(names, 2):
                requests.append({"jsonrpc": "2.0", "id": index, "method": "tools/call",
                                 "params": {"name": name, "arguments": ARGUMENTS[name]}})
            responses = rpc(binary, flags, root, env, requests, output / f"{profile}-calls")
            if responses[0]["result"] != catalogue:
                failures.append(f"{profile}: catalogue instable entre deux processus")
            calls = {}
            for name, response in zip(names, responses[1:]):
                ok = "error" not in response and response.get("result", {}).get("isError") is not True
                calls[name] = {"ok": ok, "error": response.get("error")}
                if not ok:
                    failures.append(f"{profile}/{name}: {response}")
            summary["profiles"][profile] = {
                "command": [str(binary), "mcp", *flags], "tools": len(tools),
                "schema_bytes": len(schemas), "approx_tokens": (len(schemas) + 3) // 4,
                "schema_sha256": hashlib.sha256(schemas).hexdigest(), "calls": calls,
            }
    summary["fixtures_removed"] = not root.exists()
    summary["failures"] = failures
    (output / "summary.json").write_text(json.dumps(summary, ensure_ascii=False, indent=2) + "\n")
    for name, profile in summary["profiles"].items():
        print(f"{name}: {profile['tools']} outils, {profile['schema_bytes']} octets, "
              f"{profile['approx_tokens']} jetons approchés, "
              f"{sum(call['ok'] for call in profile['calls'].values())} appels réussis")
    print(f"Fixtures supprimées : {summary['fixtures_removed']}; erreurs : {len(failures)}")
    if failures:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
