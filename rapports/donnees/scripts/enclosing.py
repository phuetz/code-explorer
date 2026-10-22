# Usage : enclosing.py RACINE fichier:ligne ... — fonction englobante (Classe.methode) via ast.
import ast, sys
root = sys.argv[1]
for arg in sys.argv[2:]:
    f, ln = arg.rsplit(":", 1); ln = int(ln)
    tree = ast.parse(open(f"{root}/{f}", encoding="utf-8").read())
    best = None
    def walk(node, prefix):
        global best
        for ch in ast.iter_child_nodes(node):
            if isinstance(ch, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                name = f"{prefix}{ch.name}"
                if ch.lineno <= ln <= ch.end_lineno:
                    if not isinstance(ch, ast.ClassDef): best = (name, ch.lineno)
                    walk(ch, name + ".")
            else:
                walk(ch, prefix)
    walk(tree, "")
    print(f"{arg} -> {best}")
