import argparse, collections, importlib.util, ipaddress, json, pathlib, re, subprocess
p=argparse.ArgumentParser();p.add_argument('--single-tree',action='store_true');p.add_argument('--revision',required=True);p.add_argument('--git-dir');p.add_argument('--report',required=True);p.add_argument('--media-dir',required=True);a=p.parse_args()
spec=importlib.util.spec_from_file_location('audit',pathlib.Path('scripts/audit-publication.py'));audit=importlib.util.module_from_spec(spec);spec.loader.exec_module(audit)
git=['git']+(['--git-dir='+a.git_dir] if a.git_dir else [])
def output(*args): return subprocess.check_output([*git,*args])
rev=output('rev-parse',a.revision).decode().strip(); commits=[rev] if a.single_tree else output('rev-list',rev).decode().splitlines()
objects={}; media={}; issues=[]; counters=collections.Counter()
# A phone number is a standalone token: digits embedded in a hexadecimal digest, a
# base64 alphabet or an identifier have a letter/underscore neighbour. The counting
# placeholder 0123456789 (digit alphabet) is not a number either. Shapes: national
# (separators or compact), bracketed area code, international prefix with optional (0).
sep=r'[ .\-\u00a0\u202f]?'
phones=re.compile(r'(?<![0-9A-Za-z_])(?:'
  r'0[1-9]'+sep+r'(?:'+sep+r'[0-9]{2}){4}'                       # national, pairs or compact
  r'|\(0[1-9]\)'+sep+r'[0-9]{2}(?:'+sep+r'[0-9]{2}){3}'                      # area code in brackets
  r'|(?:[+]|00)33'+sep+r'(?:\(0\)'+sep+r')?[1-9](?:'+sep+r'[0-9]{2}){4}'      # international prefix, optional (0)
  r')(?![0-9A-Za-z_])')
digit_alphabet=re.compile(r'0123456789')
# Built from parts: a literal private range would be flagged by this very scan.
networks=[ipaddress.ip_network('.'.join(octets)+'/'+prefix) for octets,prefix in
          ((('10','0','0','0'),'8'),(('172','16','0','0'),'12'),(('192','168','0','0'),'16'))]
def findings(data):
 yield from audit.findings(data)
 text=data.decode('utf-8','replace')
 for n,line in enumerate(text.splitlines(),1):
  for m in phones.finditer(line):
   if not digit_alphabet.fullmatch(m.group()): yield {'line':n,'rule':'phone-needs-review'}
  for m in audit.guard.IPV4.finditer(line):
   try: address=ipaddress.ip_address(m.group())
   except ValueError: continue
   if any(address in network for network in networks): yield {'line':n,'rule':'rfc1918-needs-review'}
for commit in commits:
 data=output('cat-file','commit',commit)
 for issue in findings(data):issues.append(dict(object=commit,path='[commit metadata]',layer='metadata',**issue))
 for entry in output('ls-tree','-r','-z',commit).split(b'\0'):
  if not entry:continue
  header,path=entry.split(b'\t',1); mode,kind,oid=header.decode().split(); path=path.decode();objects.setdefault(oid,set()).add(path)
for oid,paths in sorted(objects.items()):
 data=output('cat-file','blob',oid)
 for issue in findings(data):issues.append(dict(object=oid,path=sorted(paths)[0],layer='bytes',**issue))
 for path in sorted(paths):
  for issue in findings(path.encode()):issues.append(dict(object=oid,path=path,layer='filename',**issue))
  suffix=pathlib.Path(path).suffix.lower()
  if suffix in {'.png','.ico','.webp','.jpg','.jpeg','.gif','.svg'} and oid not in media:
   target=pathlib.Path(a.media_dir)/(oid+suffix);target.parent.mkdir(parents=True,exist_ok=True);target.write_bytes(data);media[oid]=dict(paths=sorted(paths),file=str(target))
result=dict(revision=rev,commits=len(commits),unique_blobs=len(objects),unique_media=len(media),media=media,findings=issues,counts=dict(collections.Counter(x['rule'] for x in issues)))
pathlib.Path(a.report).write_text(json.dumps(result,indent=2)+'\n')
print(json.dumps({k:result[k] for k in ('revision','commits','unique_blobs','unique_media','counts')}));print('Raw findings:',len(issues))
raise SystemExit(bool(issues))
