//! Shared, case-insensitive scope index for VB6/VBA and Fortran.
//! No global best-effort fallback for members, imports or ambiguous declarations.
use super::*;

#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct LegacyData {
    #[serde(default)]
    pub diagnostics: Vec<(String, String)>,
    pub scopes: Vec<Scope>,
    pub calls: Vec<LegacyCall>,
    pub includes: Vec<(String, String)>,
}
impl LegacyData {
    pub(crate) fn is_empty(&self) -> bool {
        self.diagnostics.is_empty()
            && self.scopes.is_empty()
            && self.calls.is_empty()
            && self.includes.is_empty()
    }

    pub(super) fn merge(&mut self, other: Self) {
        self.diagnostics.extend(other.diagnostics);
        self.scopes.extend(other.scopes);
        self.calls.extend(other.calls);
        self.includes.extend(other.includes);
    }
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Scope {
    pub id: String,
    pub parent: Option<String>,
    pub file: String,
    pub language: SupportedLanguage,
    pub name: String,
    pub kind: String,
    pub public: bool,
    pub private_default: bool,
    pub visibility: HashMap<String, bool>,
    // None blocks resolution (arrays, scalars, opaque receivers, dummy procedures).
    pub variables: HashMap<String, Option<String>>,
    pub uses: Vec<Use>,
    pub dummy: HashSet<String>,
    pub externals: HashSet<String>,
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Use {
    pub module: String,
    pub only: bool,
    pub intrinsic: bool,
    pub names: HashMap<String, String>,
}
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct LegacyCall {
    pub source: String,
    pub name: String,
    pub receiver: Option<String>,
    pub line: usize,
    // bare VB references may only bind to functions/property getters.
    pub bare: bool,
    pub function: bool,
}

pub(super) fn empty() -> FileParsed {
    FileParsed::default()
}
pub(super) fn text<'a>(n: tree_sitter::Node, source: &'a str) -> &'a str {
    n.utf8_text(source.as_bytes()).unwrap_or("")
}
pub(super) fn children(n: tree_sitter::Node) -> Vec<tree_sitter::Node> {
    let mut c = n.walk();
    n.named_children(&mut c).collect()
}
pub(super) fn child<'a>(n: tree_sitter::Node<'a>, kind: &str) -> Option<tree_sitter::Node<'a>> {
    children(n).into_iter().find(|n| n.kind() == kind)
}
pub(crate) fn edge(a: &str, b: &str, kind: RelationshipType, reason: String) -> GraphRelationship {
    GraphRelationship {
        id: format!("legacy_{}_{}_{}", kind.as_str(), a, b),
        source_id: a.into(),
        target_id: b.into(),
        rel_type: kind,
        confidence: 1.0,
        reason,
        step: None,
    }
}
pub(super) fn root(file: &FileEntry, language: SupportedLanguage) -> Scope {
    Scope {
        id: generate_id("File", &file.path),
        parent: None,
        file: file.path.clone(),
        language,
        name: file.path.clone(),
        kind: "file".into(),
        public: false,
        private_default: false,
        visibility: HashMap::new(),
        variables: HashMap::new(),
        uses: vec![],
        dummy: HashSet::new(),
        externals: HashSet::new(),
    }
}
pub(super) fn symbol(
    out: &mut FileParsed,
    file: &FileEntry,
    ast: tree_sitter::Node,
    name: &str,
    declaration: (&str, NodeLabel),
    parent: usize,
    public: bool,
) -> usize {
    let (kind, label) = declaration;
    let parent_scope = &out.extracted.legacy.scopes[parent];
    let mut scope = root(file, parent_scope.language);
    scope.id = generate_id(
        label.as_str(),
        &format!("{}:{}:{}", file.path, ast.start_byte(), name),
    );
    scope.parent = Some(parent_scope.id.clone());
    scope.name = name.into();
    scope.kind = kind.into();
    scope.public = public;
    out.nodes.push(GraphNode {
        id: scope.id.clone(),
        label,
        properties: NodeProperties {
            name: name.into(),
            file_path: file.path.clone(),
            language: Some(scope.language),
            start_line: Some(ast.start_position().row as u32 + 1),
            end_line: Some(ast.end_position().row as u32 + 1),
            is_exported: Some(public),
            description: Some(format!("{} {kind} (experimental)", scope.language)),
            ..Default::default()
        },
    });
    out.relationships.push(edge(
        &parent_scope.id,
        &scope.id,
        RelationshipType::Defines,
        "lexical declaration".into(),
    ));
    out.extracted.legacy.scopes.push(scope);
    out.extracted.legacy.scopes.len() - 1
}

#[derive(Default)]
struct OpaqueExports<'a> {
    names: HashMap<&'a str, HashSet<String>>,
    wildcard: HashSet<&'a str>,
    // Prefixes reexported by a public module (`omp_`, `ieee_`). Not expanded:
    // the importer blocks any matching name that is not a known procedure.
    prefixes: HashMap<&'a str, Vec<&'static str>>,
}

struct Index<'a> {
    scopes: HashMap<&'a str, &'a Scope>,
    projects: HashMap<String, Vec<String>>,
    use_members: HashMap<(&'a str, String, bool), Vec<&'a Scope>>,
    unknown_uses: HashSet<&'a str>,
    unknown_names: HashSet<(&'a str, String)>,
    // Importer scope → known modules whose reexported names are not all known.
    wildcard_from: HashMap<&'a str, HashSet<&'a str>>,
    // Importer scope → prefixes occupied by a standard module used without ONLY.
    standard_prefixes: HashMap<&'a str, Vec<&'static str>>,
    // Original name removed by a rename (`local => original`). It is not in scope.
    renamed_away: HashSet<(&'a str, String)>,
    children: HashMap<(&'a str, String, bool, bool), Vec<&'a Scope>>,
    modules: HashMap<(SupportedLanguage, String, String), Vec<&'a Scope>>,
    globals: HashMap<(SupportedLanguage, String, String, bool), Vec<&'a Scope>>,
}
impl<'a> Index<'a> {
    fn new(data: &'a LegacyData, repo: &std::path::Path) -> Self {
        let mut index = Self {
            projects: vb_projects(repo, data),
            use_members: HashMap::new(),
            unknown_uses: HashSet::new(),
            unknown_names: HashSet::new(),
            wildcard_from: HashMap::new(),
            standard_prefixes: HashMap::new(),
            renamed_away: HashSet::new(),
            scopes: data.scopes.iter().map(|s| (s.id.as_str(), s)).collect(),
            children: HashMap::new(),
            modules: HashMap::new(),
            globals: HashMap::new(),
        };
        for s in &data.scopes {
            let name = s.name.to_ascii_lowercase();
            if matches!(s.kind.as_str(), "module" | "class" | "form") {
                for project in index.projects_for(s) {
                    bounded_insert(&mut index.modules, (s.language, project, name.clone()), s);
                }
            }
            if let Some(p) = s.parent.as_deref() {
                for external in [false, true] {
                    for bare in [false, true] {
                        let parent = index.scopes.get(p).copied();
                        let accessible = !external
                            || (s.public
                                && parent.is_some_and(|p| {
                                    *p.visibility.get(&name).unwrap_or(&!p.private_default)
                                }));
                        if callable(s)
                            && accessible
                            && (!bare || matches!(s.kind.as_str(), "function" | "property_get"))
                        {
                            bounded_insert(
                                &mut index.children,
                                (p, name.clone(), external, bare),
                                s,
                            );
                        }
                    }
                }
                if callable(s)
                    && index.scopes.get(p).is_some_and(|parent| {
                        (s.language == SupportedLanguage::Fortran && parent.kind == "file")
                            || (s.language == SupportedLanguage::Vb6
                                && parent.kind == "module"
                                && s.public)
                    })
                {
                    for project in index.projects_for(s) {
                        bounded_insert(
                            &mut index.globals,
                            (s.language, project.clone(), name.clone(), false),
                            s,
                        );
                        if matches!(s.kind.as_str(), "function" | "property_get") {
                            bounded_insert(
                                &mut index.globals,
                                (s.language, project, name.clone(), true),
                                s,
                            );
                        }
                    }
                }
            }
        }
        // Materialize USE bindings once. Calls do not rescan every USE or every
        // module's symbols. Cost follows declared import bindings, not C × U.
        let mut exports: HashMap<&str, Vec<&Scope>> = HashMap::new();
        for ((parent, _, external, bare), members) in &index.children {
            if *external && !bare {
                exports.entry(parent).or_default().extend(members);
            }
        }
        let opaque = index.opaque_exports(data, &exports);
        for scope in &data.scopes {
            for u in &scope.uses {
                let module = if u.intrinsic {
                    None
                } else {
                    index.module(scope, &u.module)
                };
                // A project module of the same name wins. `intrinsic` forces the
                // standard module when we know that module.
                let standard = module
                    .is_none()
                    .then(|| standard_module(&u.module))
                    .flatten();
                for (local, original) in &u.names {
                    if local != original {
                        index
                            .renamed_away
                            .insert((scope.id.as_str(), original.clone()));
                    }
                    for bare in [false, true] {
                        let key = (scope.id.as_str(), local.clone(), bare);
                        index.use_members.entry(key.clone()).or_default();
                        if let Some(module) = module {
                            for target in index.members(module, original, true, bare) {
                                insert_unique(&mut index.use_members, key.clone(), target);
                            }
                        }
                    }
                    // A wildcard module may still contain this procedure. That
                    // procedure hides the unknown reexport; do not block it.
                    if module.is_some_and(|m| {
                        m.variables.contains_key(original)
                            || opaque
                                .names
                                .get(m.id.as_str())
                                .is_some_and(|names| names.contains(original))
                            || (opaque.wildcard.contains(m.id.as_str())
                                && index.members(m, original, true, false).is_empty()
                                && index.members(m, original, true, true).is_empty())
                    }) || (module.is_none() && (!u.intrinsic || standard.is_some()))
                    {
                        index
                            .unknown_names
                            .insert((scope.id.as_str(), local.clone()));
                    }
                }
                if u.only {
                    continue;
                }
                let hidden: HashSet<_> = u
                    .names
                    .iter()
                    .filter(|(a, b)| a != b)
                    .map(|(_, b)| b.as_str())
                    .collect();
                if let Some(module) = module {
                    // Imported data occupies the same namespace as procedures.
                    // Keep blockers separate from candidates: a callable from another
                    // USE must not win over an array/scalar with the same local name.
                    // A wildcard does not blank the importer: its own procedures and
                    // a unique external stay resolvable. See wildcard_conflicts.
                    if opaque.wildcard.contains(module.id.as_str()) {
                        index
                            .wildcard_from
                            .entry(scope.id.as_str())
                            .or_default()
                            .insert(module.id.as_str());
                    }
                    for name in opaque.names.get(module.id.as_str()).into_iter().flatten() {
                        if !hidden.contains(name.as_str()) {
                            index
                                .unknown_names
                                .insert((scope.id.as_str(), name.clone()));
                        }
                    }
                    if !module.private_default {
                        if let Some(prefixes) = opaque.prefixes.get(module.id.as_str()) {
                            for prefix in prefixes {
                                index.add_prefix(scope.id.as_str(), prefix);
                            }
                        }
                    }
                    for target in exports.get(module.id.as_str()).into_iter().flatten() {
                        let name = target.name.to_ascii_lowercase();
                        if hidden.contains(name.as_str()) {
                            continue;
                        }
                        insert_unique(
                            &mut index.use_members,
                            (scope.id.as_str(), name.clone(), false),
                            target,
                        );
                        if matches!(target.kind.as_str(), "function" | "property_get") {
                            insert_unique(
                                &mut index.use_members,
                                (scope.id.as_str(), name, true),
                                target,
                            );
                        }
                    }
                } else if let Some(std) = standard {
                    index.block_standard(scope.id.as_str(), std, &hidden);
                } else if !u.intrinsic {
                    index.unknown_uses.insert(scope.id.as_str());
                }
            }
        }
        index
    }
    // Track exported names, not transitive call targets. Every reexport remains
    // opaque, so it can never turn into a global homonym. A worklist visits each
    // (module, name) once; cycles terminate and calls do not traverse USE chains.
    fn opaque_exports(
        &self,
        data: &'a LegacyData,
        exports: &HashMap<&str, Vec<&Scope>>,
    ) -> OpaqueExports<'a> {
        let mut result = OpaqueExports::default();
        let mut dependents: HashMap<&str, Vec<(&Scope, &Use)>> = HashMap::new();
        let mut pending = std::collections::VecDeque::new();
        for scope in data
            .scopes
            .iter()
            .filter(|s| s.language == SupportedLanguage::Fortran && s.kind == "module")
        {
            for name in scope.variables.keys() {
                pending.push_back((scope, Some(name.clone()), true));
            }
            for target in exports.get(scope.id.as_str()).into_iter().flatten() {
                pending.push_back((scope, Some(target.name.to_ascii_lowercase()), false));
            }
            for u in &scope.uses {
                let found = (!u.intrinsic)
                    .then(|| self.module(scope, &u.module))
                    .flatten();
                if let Some(module) = found {
                    dependents
                        .entry(module.id.as_str())
                        .or_default()
                        .push((scope, u));
                    continue;
                }
                let Some(std) = standard_module(&u.module) else {
                    if u.only {
                        for name in u.names.keys() {
                            pending.push_back((scope, Some(name.clone()), true));
                        }
                    } else {
                        pending.push_back((scope, None, true));
                    }
                    continue;
                };
                // Known standard module, absent from the tree: block its names,
                // do not mark the whole module as an opaque wildcard.
                if u.only {
                    for name in u.names.keys() {
                        pending.push_back((scope, Some(name.clone()), true));
                    }
                    continue;
                }
                if let Some(prefix) = std.prefix {
                    if scope.private_default {
                        for (name, public) in &scope.visibility {
                            if *public && name.starts_with(prefix) {
                                pending.push_back((scope, Some(name.clone()), true));
                            }
                        }
                    } else {
                        let slot = result.prefixes.entry(scope.id.as_str()).or_default();
                        if !slot.contains(&prefix) {
                            slot.push(prefix);
                        }
                    }
                }
                for name in std.names {
                    pending.push_back((scope, Some((*name).to_string()), true));
                }
            }
        }
        propagate_prefixes(&self.scopes, &dependents, &mut result.prefixes);
        // A PRIVATE bridge can explicitly reexport individual imported names.
        // Turn incoming prefixes into named blockers for these PUBLIC exports;
        // the worklist below then propagates them with ordinary visibility.
        for (id, prefixes) in &result.prefixes {
            let module = self.scopes[id];
            if module.private_default {
                for (name, public) in &module.visibility {
                    if *public && prefixes.iter().any(|prefix| name.starts_with(prefix)) {
                        pending.push_back((module, Some(name.clone()), true));
                    }
                }
            }
        }
        let mut seen = HashSet::new();
        while let Some((module, name, opaque)) = pending.pop_front() {
            if let Some(name) = &name {
                if !*module
                    .visibility
                    .get(name)
                    .unwrap_or(&!module.private_default)
                {
                    continue;
                }
                if opaque {
                    result
                        .names
                        .entry(module.id.as_str())
                        .or_default()
                        .insert(name.clone());
                }
            } else if module.private_default {
                // An unknown import cannot escape a PRIVATE module except under
                // an explicitly PUBLIC name. Preserve that restriction downstream.
                for (name, public) in &module.visibility {
                    if *public {
                        pending.push_back((module, Some(name.clone()), true));
                    }
                }
                continue;
            } else {
                result.wildcard.insert(module.id.as_str());
            }
            if !seen.insert((module.id.as_str(), name.clone())) {
                continue;
            }
            for (importer, u) in dependents.get(module.id.as_str()).into_iter().flatten() {
                for (local, original) in &u.names {
                    if name.as_ref().map_or(true, |name| name == original) {
                        pending.push_back((*importer, Some(local.clone()), true));
                    }
                }
                if !u.only
                    && !name.as_ref().is_some_and(|name| {
                        u.names
                            .iter()
                            .any(|(local, original)| local != original && original == name)
                    })
                {
                    pending.push_back((*importer, name.clone(), true));
                }
            }
        }
        result
    }
    fn projects_for(&self, source: &Scope) -> Vec<String> {
        self.projects
            .get(&source.file)
            .cloned()
            .unwrap_or_else(|| vec![String::new()])
    }
    fn module(&self, source: &Scope, name: &str) -> Option<&'a Scope> {
        let mut candidates: Vec<_> = self
            .projects_for(source)
            .into_iter()
            .flat_map(|project| {
                self.modules
                    .get(&(source.language, project, name.to_ascii_lowercase()))
                    .into_iter()
                    .flatten()
                    .copied()
            })
            .collect();
        candidates.sort_by_key(|s| &s.id);
        candidates.dedup_by_key(|s| &s.id);
        (candidates.len() == 1).then(|| candidates[0])
    }
    fn members(&self, scope: &Scope, name: &str, external: bool, bare: bool) -> Vec<&'a Scope> {
        self.children
            .get(&(scope.id.as_str(), name.to_ascii_lowercase(), external, bare))
            .cloned()
            .unwrap_or_default()
    }

    fn var(&self, mut scope: &'a Scope, name: &str) -> Option<&'a Option<String>> {
        loop {
            if let Some(v) = scope.variables.get(&name.to_ascii_lowercase()) {
                return Some(v);
            }
            scope = self.scopes.get(scope.parent.as_deref()?)?;
        }
    }
    fn resolve(&self, source: &'a Scope, call: &LegacyCall) -> Vec<&'a Scope> {
        let name = call.name.to_ascii_lowercase();
        if let Some(receiver) = &call.receiver {
            if source.language != SupportedLanguage::Vb6 {
                return vec![];
            }
            let module = match self.var(source, receiver) {
                Some(Some(ty)) => self.module(source, ty),
                Some(None) => None,
                None if receiver.eq_ignore_ascii_case("Me") => source
                    .parent
                    .as_deref()
                    .and_then(|p| self.scopes.get(p).copied()),
                None => self
                    .module(source, receiver)
                    .filter(|s| s.kind == "module" || s.kind == "form"),
            };
            return module
                .map(|m| {
                    self.members(
                        m,
                        &name,
                        m.id != source.id && source.parent.as_deref() != Some(&m.id),
                        call.bare,
                    )
                })
                .unwrap_or_default();
        }
        if self.var(source, &name).is_some() {
            return vec![];
        }
        let mut scope = source;
        loop {
            let local = if source.language == SupportedLanguage::Fortran && scope.kind == "file" {
                vec![]
            } else {
                self.members(scope, &name, false, call.bare)
            };
            if !local.is_empty() {
                return local;
            }
            if self.unknown_uses.contains(scope.id.as_str())
                || self
                    .unknown_names
                    .contains(&(scope.id.as_str(), name.clone()))
            {
                return vec![];
            }
            if let Some(used) = self
                .use_members
                .get(&(scope.id.as_str(), name.clone(), call.bare))
            {
                // Another wildcard import may export the same name. The
                // wildcard module's own procedure is not that collision.
                if self.wildcard_conflicts(scope.id.as_str(), used) {
                    return vec![];
                }
                return used.clone();
            }
            if self.blocked_by_standard(scope.id.as_str(), &name) {
                return vec![];
            }
            let Some(parent) = scope.parent.as_deref().and_then(|p| self.scopes.get(p)) else {
                break;
            };
            scope = parent;
        }
        if source.language == SupportedLanguage::Fortran && call.function && intrinsic(&name) {
            let mut scope = Some(source);
            let mut external = false;
            while let Some(s) = scope {
                external |= s.externals.contains(&name);
                scope = s
                    .parent
                    .as_deref()
                    .and_then(|p| self.scopes.get(p).copied());
            }
            if !external {
                return vec![];
            }
        }
        let mut candidates: Vec<_> = self
            .projects_for(source)
            .into_iter()
            .flat_map(|project| {
                self.globals
                    .get(&(source.language, project, name.clone(), call.bare))
                    .into_iter()
                    .flatten()
                    .copied()
            })
            .collect();
        candidates.sort_by_key(|s| &s.id);
        candidates.dedup_by_key(|s| &s.id);
        candidates
    }

    fn add_prefix(&mut self, scope: &'a str, prefix: &'static str) {
        let slot = self.standard_prefixes.entry(scope).or_default();
        if !slot.contains(&prefix) {
            slot.push(prefix);
        }
    }

    fn block_standard(&mut self, scope: &'a str, std: StandardModule, hidden: &HashSet<&str>) {
        if let Some(prefix) = std.prefix {
            self.add_prefix(scope, prefix);
        }
        for name in std.names {
            if !hidden.contains(name) {
                self.unknown_names.insert((scope, (*name).to_string()));
            }
        }
    }

    fn blocked_by_standard(&self, scope: &str, name: &str) -> bool {
        if self.renamed_away.contains(&(scope, name.to_string())) {
            return false;
        }
        self.standard_prefixes
            .get(scope)
            .is_some_and(|prefixes| prefixes.iter().any(|prefix| name.starts_with(prefix)))
    }

    // True when an imported wildcard module does not itself contain every
    // candidate. That module may still reexport the name, so the candidate
    // from another USE is not unique. Empty candidate lists stay empty.
    fn wildcard_conflicts(&self, scope: &str, used: &[&'a Scope]) -> bool {
        if used.is_empty() {
            return false;
        }
        let Some(wild) = self.wildcard_from.get(scope) else {
            return false;
        };
        wild.iter().any(|module_id| {
            used.iter()
                .all(|target| target.parent.as_deref() != Some(*module_id))
        })
    }
}
// Two candidates are enough to prove ambiguity. Lookup cost never grows with
// a repository full of homonyms, including private/public and bare-call views.
fn bounded_insert<K: Eq + std::hash::Hash, V>(map: &mut HashMap<K, Vec<V>>, key: K, value: V) {
    let candidates = map.entry(key).or_default();
    if candidates.len() < 2 {
        candidates.push(value);
    }
}
fn callable(s: &Scope) -> bool {
    matches!(
        s.kind.as_str(),
        "subroutine" | "function" | "sub" | "property_get" | "property_let" | "property_set"
    )
}

pub(crate) fn resolve_calls(graph: &mut KnowledgeGraph, data: &LegacyData, repo: &std::path::Path) {
    let index = Index::new(data, repo);
    for call in &data.calls {
        let Some(source) = index.scopes.get(call.source.as_str()) else {
            continue;
        };
        let targets = index.resolve(source, call);
        if targets.len() == 1 {
            graph.add_relationship(edge(
                &call.source,
                &targets[0].id,
                RelationshipType::Calls,
                format!(
                    "{} scoped call {} @ {}:{}",
                    source.language, call.name, source.file, call.line
                ),
            ));
        } else if !call.bare {
            if let Some(node) = graph.get_node_mut(&call.source) {
                let notes = node.properties.ambiguous_calls.get_or_insert_with(Vec::new);
                notes.push(format!(
                    "{} {}: {} proven candidates @ {}:{}",
                    source.language,
                    call.name,
                    targets.len(),
                    source.file,
                    call.line
                ));
            }
        }
    }
}

pub(crate) fn resolve_imports(
    data: &LegacyData,
    files: &[FileEntry],
    repo: &std::path::Path,
) -> Vec<(String, String)> {
    let index = Index::new(data, repo);
    let paths: HashSet<_> = files.iter().map(|f| f.path.as_str()).collect();
    let mut basenames: HashMap<String, Vec<&str>> = HashMap::new();
    for f in files {
        if let Some(name) = std::path::Path::new(&f.path).file_name() {
            basenames
                .entry(name.to_string_lossy().to_ascii_lowercase())
                .or_default()
                .push(&f.path);
        }
    }
    let mut result = HashSet::new();
    for scope in &data.scopes {
        for u in &scope.uses {
            if !u.intrinsic {
                if let Some(m) = index.module(scope, &u.module) {
                    result.insert((scope.file.clone(), m.file.clone()));
                }
            }
        }
        if scope.language == SupportedLanguage::Vb6 {
            for ty in scope.variables.values().flatten() {
                if let Some(m) = index.module(scope, ty) {
                    result.insert((scope.file.clone(), m.file.clone()));
                }
            }
        }
    }
    for call in &data.calls {
        if let Some(scope) = index
            .scopes
            .get(call.source.as_str())
            .filter(|s| s.language == SupportedLanguage::Vb6)
        {
            if let Some(receiver) = &call.receiver {
                if index.var(scope, receiver).is_none() {
                    if let Some(m) = index
                        .module(scope, receiver)
                        .filter(|m| matches!(m.kind.as_str(), "module" | "form"))
                    {
                        result.insert((scope.file.clone(), m.file.clone()));
                    }
                }
            }
        }
    }
    for (file, include) in &data.includes {
        let relative = std::path::Path::new(file)
            .parent()
            .unwrap_or(std::path::Path::new(""))
            .join(include)
            .to_string_lossy()
            .replace('\\', "/");
        if paths.contains(relative.as_str()) {
            result.insert((file.clone(), relative));
        } else if let Some(matches) = basenames.get(&include.to_ascii_lowercase()) {
            if matches.len() == 1 {
                result.insert((file.clone(), matches[0].into()));
            }
        }
    }
    result.retain(|(a, b)| a != b);
    let mut result: Vec<_> = result.into_iter().collect();
    result.sort();
    result
}

// VBP membership is semantic evidence: sibling applications often embed copies
// of the same class. Never choose the nearest directory or the first homonym.
fn vb_projects(repo: &std::path::Path, data: &LegacyData) -> HashMap<String, Vec<String>> {
    let mut known: HashMap<String, Vec<String>> = HashMap::new();
    for scope in &data.scopes {
        if scope.language == SupportedLanguage::Vb6 && scope.kind == "file" {
            known
                .entry(scope.file.to_ascii_lowercase())
                .or_default()
                .push(scope.file.clone());
        }
    }
    let mut result: HashMap<String, Vec<String>> = HashMap::new();
    if known.is_empty() {
        return result;
    }
    for entry in ignore::WalkBuilder::new(repo)
        .hidden(false)
        .build()
        .filter_map(Result::ok)
    {
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("vbp"))
        {
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let Ok(relative) = path.strip_prefix(repo) else {
            continue;
        };
        let project = relative.to_string_lossy().replace('\\', "/");
        for line in String::from_utf8_lossy(&bytes).lines() {
            let Some((kind, raw)) = line.split_once('=') else {
                continue;
            };
            if !matches!(
                kind.trim().to_ascii_lowercase().as_str(),
                "module" | "class" | "form" | "usercontrol" | "propertypage"
            ) {
                continue;
            }
            let raw = raw
                .rsplit_once(';')
                .map(|(_, p)| p)
                .unwrap_or(raw)
                .trim()
                .trim_matches('"')
                .replace('\\', "/");
            if raw.starts_with('/') || raw.contains(':') {
                continue;
            }
            let joined = relative
                .parent()
                .unwrap_or(std::path::Path::new(""))
                .join(raw);
            let mut components = Vec::new();
            let mut escaped = false;
            for part in joined.components() {
                match part {
                    std::path::Component::Normal(p) => {
                        components.push(p.to_string_lossy().to_string())
                    }
                    std::path::Component::ParentDir => {
                        escaped |= components.pop().is_none();
                    }
                    _ => {}
                }
            }
            if escaped {
                continue;
            }
            if let Some(files) = known
                .get(&components.join("/").to_ascii_lowercase())
                .filter(|files| files.len() == 1)
            {
                result
                    .entry(files[0].clone())
                    .or_default()
                    .push(project.clone());
            }
        }
    }
    for projects in result.values_mut() {
        projects.sort();
        projects.dedup();
    }
    result
}

struct StandardModule {
    prefix: Option<&'static str>,
    names: &'static [&'static str],
}

// Public names of intrinsic modules that are not in the indexed tree.
// `omp_` and `ieee_` cover every public name of those modules. `c_` is too
// wide for iso_c_binding, so that module lists its names. A project module
// of the same name stays preferred unless the USE says `intrinsic`.
fn standard_module(name: &str) -> Option<StandardModule> {
    let lower = name.to_ascii_lowercase();
    if lower == "iso_fortran_env" {
        return Some(StandardModule {
            prefix: None,
            names: ISO_FORTRAN_ENV,
        });
    }
    if lower == "iso_c_binding" {
        return Some(StandardModule {
            prefix: None,
            names: ISO_C_BINDING,
        });
    }
    if matches!(
        lower.as_str(),
        "ieee_arithmetic" | "ieee_exceptions" | "ieee_features"
    ) {
        return Some(StandardModule {
            prefix: Some("ieee_"),
            names: &[],
        });
    }
    if lower == "omp_lib" {
        return Some(StandardModule {
            prefix: Some("omp_"),
            names: &[],
        });
    }
    None
}

const ISO_FORTRAN_ENV: &[&str] = &[
    "atomic_int_kind",
    "atomic_logical_kind",
    "character_kinds",
    "character_storage_size",
    "compiler_options",
    "compiler_version",
    "error_unit",
    "file_storage_size",
    "input_unit",
    "int8",
    "int16",
    "int32",
    "int64",
    "integer_kinds",
    "iostat_end",
    "iostat_eor",
    "iostat_inquire_internal_unit",
    "logical_kinds",
    "numeric_storage_size",
    "output_unit",
    "real16",
    "real32",
    "real64",
    "real128",
    "real_kinds",
    "stat_failed_image",
    "stat_locked",
    "stat_locked_other_image",
    "stat_stopped_image",
    "stat_unlocked",
    "stat_unlocked_failed_image",
];

const ISO_C_BINDING: &[&str] = &[
    "c_alert",
    "c_associated",
    "c_backspace",
    "c_bool",
    "c_carriage_return",
    "c_char",
    "c_double",
    "c_double_complex",
    "c_f_pointer",
    "c_f_procpointer",
    "c_float",
    "c_float_complex",
    "c_form_feed",
    "c_funloc",
    "c_funptr",
    "c_horizontal_tab",
    "c_int",
    "c_int16_t",
    "c_int32_t",
    "c_int64_t",
    "c_int8_t",
    "c_int_fast16_t",
    "c_int_fast32_t",
    "c_int_fast64_t",
    "c_int_fast8_t",
    "c_int_least16_t",
    "c_int_least32_t",
    "c_int_least64_t",
    "c_int_least8_t",
    "c_intmax_t",
    "c_intptr_t",
    "c_loc",
    "c_long",
    "c_long_double",
    "c_long_double_complex",
    "c_long_long",
    "c_new_line",
    "c_null_char",
    "c_null_funptr",
    "c_null_ptr",
    "c_ptr",
    "c_ptrdiff_t",
    "c_short",
    "c_signed_char",
    "c_size_t",
    "c_sizeof",
    "c_vertical_tab",
];

fn propagate_prefixes<'a>(
    scopes: &HashMap<&'a str, &'a Scope>,
    dependents: &HashMap<&str, Vec<(&'a Scope, &Use)>>,
    prefixes: &mut HashMap<&'a str, Vec<&'static str>>,
) {
    loop {
        let mut extra: Vec<(&'a str, &'static str)> = Vec::new();
        for (source, prefs) in prefixes.iter() {
            if scopes
                .get(source)
                .is_some_and(|module| module.private_default)
            {
                continue;
            }
            for (importer, u) in dependents.get(source).into_iter().flatten() {
                if u.only {
                    continue;
                }
                for prefix in prefs {
                    let already = prefixes
                        .get(importer.id.as_str())
                        .is_some_and(|have| have.contains(prefix));
                    if !already {
                        extra.push((importer.id.as_str(), *prefix));
                    }
                }
            }
        }
        if extra.is_empty() {
            break;
        }
        for (id, prefix) in extra {
            let slot = prefixes.entry(id).or_default();
            if !slot.contains(&prefix) {
                slot.push(prefix);
            }
        }
    }
}

fn intrinsic(name: &str) -> bool {
    // Standard numeric/array/character intrinsics most likely to collide with
    // external scientific helpers. Local and USE-associated definitions win first.
    matches!(
        name,
        "abs"
            | "aimag"
            | "aint"
            | "anint"
            | "ceiling"
            | "floor"
            | "int"
            | "real"
            | "dble"
            | "cmplx"
            | "conjg"
            | "nint"
            | "mod"
            | "modulo"
            | "sign"
            | "dim"
            | "max"
            | "min"
            | "dprod"
            | "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "atan2"
            | "sinh"
            | "cosh"
            | "tanh"
            | "exp"
            | "log"
            | "log10"
            | "sqrt"
            | "len"
            | "len_trim"
            | "trim"
            | "adjustl"
            | "adjustr"
            | "index"
            | "scan"
            | "verify"
            | "repeat"
            | "char"
            | "achar"
            | "ichar"
            | "iachar"
            | "size"
            | "shape"
            | "lbound"
            | "ubound"
            | "sum"
            | "product"
            | "maxval"
            | "minval"
            | "maxloc"
            | "minloc"
            | "count"
            | "all"
            | "any"
            | "dot_product"
            | "matmul"
            | "reshape"
            | "transpose"
            | "pack"
            | "unpack"
            | "spread"
            | "merge"
            | "allocated"
            | "associated"
            | "present"
            | "kind"
            | "selected_real_kind"
            | "selected_int_kind"
            | "epsilon"
            | "huge"
            | "tiny"
            | "digits"
            | "precision"
            | "range"
            | "radix"
            | "transfer"
            | "iand"
            | "ior"
            | "ieor"
            | "not"
            | "ishft"
            | "btest"
            | "ibset"
            | "ibclr"
    )
}

fn insert_unique<'a, K: Eq + std::hash::Hash>(
    map: &mut HashMap<K, Vec<&'a Scope>>,
    key: K,
    value: &'a Scope,
) {
    let candidates = map.entry(key).or_default();
    if candidates.len() < 2 && !candidates.iter().any(|s| s.id == value.id) {
        candidates.push(value);
    }
}
