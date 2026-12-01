#!/usr/bin/env python3
"""Télécharge uniquement les corpus publics figés, sans Git ni exécution de code tiers."""
import argparse, hashlib, io, json, pathlib, tarfile, urllib.request
HERE = pathlib.Path(__file__).resolve().parent
ap = argparse.ArgumentParser()
ap.add_argument('--root', type=pathlib.Path, required=True)
args = ap.parse_args()
for c in json.loads((HERE / 'corpora.json').read_text()):
    dest = args.root / c['name']
    if dest.exists():
        raise SystemExit(f'Refus d’écraser {dest}')
    url = f"https://codeload.github.com/{c['repository']}/tar.gz/{c['commit']}"
    req = urllib.request.Request(url, headers={'User-Agent': 'code-explorer-legacy-bench'})
    with urllib.request.urlopen(req, timeout=120) as response:
        data = response.read()
    assert hashlib.sha256(data).hexdigest() == c['archive_sha256'], f'Archive modifiée : {url}'
    dest.mkdir(parents=True)
    with tarfile.open(fileobj=io.BytesIO(data), mode='r:gz') as archive:
        for member in archive.getmembers():
            parts = pathlib.PurePosixPath(member.name).parts[1:]
            if not parts or member.issym() or member.islnk():
                continue
            member.name = str(pathlib.PurePosixPath(*parts))
            archive.extract(member, dest, filter='data')
    files = [(str(p.relative_to(dest)), hashlib.sha256(p.read_bytes()).hexdigest())
             for p in sorted(dest.rglob('*')) if p.is_file()]
    assert hashlib.sha256(json.dumps(files).encode()).hexdigest() == c['tree_sha256']
    print(c['name'], c['commit'], len(files), 'fichiers vérifiés')
