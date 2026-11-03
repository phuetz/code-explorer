use std::collections::{HashMap, HashSet};

use crate::symbol::SymbolTable;

use super::types::*;

/// Stateful context for tiered name resolution.
///
/// Wraps the symbol table and import/package maps to provide
/// a unified resolution API with caching.
pub struct ResolutionContext<'a> {
    pub symbols: &'a SymbolTable,
    pub import_map: &'a ImportMap,
    pub package_map: &'a PackageMap,
    pub named_import_map: &'a NamedImportMap,
    pub re_export_map: &'a ReExportMap,
    pub module_alias_map: &'a ModuleAliasMap,

    /// Deterministic import order, computed once per file rather than once
    /// for every distinct called name in that file.
    sorted_imports: HashMap<&'a str, Vec<&'a str>>,

    /// Per-file resolution cache: name → result (the cache is cleared when
    /// `active_file` changes).
    cache: HashMap<String, Option<TieredCandidates>>,
    /// Currently active file path for caching
    active_file: Option<String>,

    // Stats
    cache_hits: u64,
    cache_misses: u64,
}

impl<'a> ResolutionContext<'a> {
    pub fn new(
        symbols: &'a SymbolTable,
        import_map: &'a ImportMap,
        package_map: &'a PackageMap,
        named_import_map: &'a NamedImportMap,
        re_export_map: &'a ReExportMap,
        module_alias_map: &'a ModuleAliasMap,
    ) -> Self {
        let sorted_imports = import_map
            .iter()
            .map(|(file, imports)| {
                let mut imports: Vec<&str> = imports.iter().map(String::as_str).collect();
                imports.sort_unstable();
                (file.as_str(), imports)
            })
            .collect();
        Self {
            symbols,
            import_map,
            package_map,
            named_import_map,
            re_export_map,
            module_alias_map,
            sorted_imports,
            cache: HashMap::new(),
            active_file: None,
            cache_hits: 0,
            cache_misses: 0,
        }
    }

    /// Enable per-file caching. Call before processing each file.
    pub fn enable_cache(&mut self, file_path: &str) {
        if self.active_file.as_deref() != Some(file_path) {
            self.cache.clear();
            self.active_file = Some(file_path.to_string());
        }
    }

    /// Clear the per-file cache.
    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.active_file = None;
    }

    /// Resolve a name from a given file using tiered resolution.
    ///
    /// Resolution order:
    /// 1. Same-file exact match
    ///    2a. Named import binding chain walk
    ///    2a. Import-scoped fuzzy match
    ///    2b. Package-scoped fuzzy match
    /// 3. Global fuzzy match
    pub fn resolve(&mut self, name: &str, from_file: &str) -> Option<TieredCandidates> {
        self.enable_cache(from_file);
        // Check cache
        if let Some(cached) = self.cache.get(name) {
            self.cache_hits += 1;
            return cached.clone();
        }
        self.cache_misses += 1;

        let result = self.resolve_uncached(name, from_file);

        // Store in cache
        self.cache.insert(name.to_string(), result.clone());
        result
    }

    /// Resolve a name read as a JS/TS identifier: a free call `x()`,
    /// `new X()`, `extends X`, or the value of `{ run: execute }`.
    /// [`Self::resolve`] also serves member names (`this.x()`), which must
    /// keep same-file properties such as class fields.
    ///
    /// A property (object key, class field, interface member) is never the
    /// binding a bare identifier reads, so same-file properties are skipped:
    /// another same-file definition of the name wins, else the named import.
    /// Without either, there is no target. The later tiers match by name
    /// only, and a homonymous property usually means the identifier is a
    /// local the index does not hold (destructured prop, parameter).
    pub fn resolve_lexical(&mut self, name: &str, from_file: &str) -> Option<TieredCandidates> {
        let resolved = self.resolve(name, from_file)?;
        let has_property = resolved.tier == ResolutionTier::SameFile
            && is_js_ts_file(from_file)
            && resolved
                .candidates
                .iter()
                .any(|def| def.symbol_type == crate::graph::NodeLabel::Property);
        if !has_property {
            return Some(resolved);
        }
        let bindings: Vec<_> = resolved
            .candidates
            .iter()
            .filter(|def| def.symbol_type != crate::graph::NodeLabel::Property)
            .cloned()
            .collect();
        if !bindings.is_empty() && !self.is_member_alias(&bindings, name, from_file) {
            return Some(TieredCandidates {
                tier: ResolutionTier::SameFile,
                candidates: bindings,
            });
        }
        self.resolve_named_import(name, from_file)
    }

    /// Tier 2a alone: follow the named import binding of `name` in `from_file`.
    fn resolve_named_import(&self, name: &str, from_file: &str) -> Option<TieredCandidates> {
        let binding = self.named_import_map.get(from_file)?.get(name)?;
        let mut visited = HashSet::new();
        let candidates =
            self.resolve_module_export(&binding.source_path, &binding.exported_name, &mut visited);
        (!candidates.is_empty()).then_some(TieredCandidates {
            tier: ResolutionTier::NamedImport,
            candidates,
        })
    }

    /// JS/TS module member aliases are also indexed as constants. The
    /// binding describes their callable target, so do not let that new
    /// Const node mask the named import resolution.
    fn is_member_alias(
        &self,
        defs: &[std::sync::Arc<crate::symbol::SymbolDefinition>],
        name: &str,
        from_file: &str,
    ) -> bool {
        is_js_ts_file(from_file)
            && defs
                .iter()
                .all(|def| def.symbol_type == crate::graph::NodeLabel::Const)
            && self
                .named_import_map
                .get(from_file)
                .is_some_and(|bindings| bindings.contains_key(name))
    }

    fn resolve_uncached(&self, name: &str, from_file: &str) -> Option<TieredCandidates> {
        // Tier 1: Same-file exact match
        if let Some(defs) = self.symbols.lookup_in_file(from_file, name) {
            if !defs.is_empty() && !self.is_member_alias(defs, name, from_file) {
                return Some(TieredCandidates {
                    tier: ResolutionTier::SameFile,
                    candidates: defs.to_vec(),
                });
            }
        }

        // Tier 2a: Named import binding chain
        if let Some(resolved) = self.resolve_named_import(name, from_file) {
            return Some(resolved);
        }

        // Tier 2a: Import-scoped
        if let Some(imported_files) = self.sorted_imports.get(from_file) {
            let mut candidates = Vec::new();
            for imported_file in imported_files {
                if let Some(defs) = self.symbols.lookup_in_file(imported_file, name) {
                    for def in defs {
                        if def.is_exported {
                            candidates.push(def.clone());
                        }
                    }
                }
                let mut visited = HashSet::new();
                candidates.extend(self.resolve_module_export(imported_file, name, &mut visited));
            }
            dedupe_candidates(&mut candidates);
            if !candidates.is_empty() {
                return Some(TieredCandidates {
                    tier: ResolutionTier::ImportScoped,
                    candidates,
                });
            }
        }

        // Tier 2b: Package-scoped
        if let Some(package_dirs) = self.package_map.get(from_file) {
            let mut candidates = Vec::new();
            if let Some(global_defs) = self.symbols.lookup_global(name) {
                for def in global_defs {
                    if def.is_exported && compatible_languages(from_file, &def.file_path) {
                        for pkg_dir in package_dirs {
                            // Use path-segment boundary matching rather than
                            // raw substring containment: `models` must not
                            // match `legacy_models/` or `submodels/`. A
                            // def's `file_path` belongs to a package when it
                            // is exactly equal to, starts with `{pkg_dir}/`,
                            // or contains `/{pkg_dir}/` as a segment.
                            let fp = def.file_path.as_str();
                            let pd = pkg_dir.as_str();
                            let matches = fp == pd
                                || fp.starts_with(&format!("{pd}/"))
                                || fp.contains(&format!("/{pd}/"));
                            if matches {
                                candidates.push(def.clone());
                                break;
                            }
                        }
                    }
                }
            }
            if !candidates.is_empty() {
                return Some(TieredCandidates {
                    tier: ResolutionTier::PackageScoped,
                    candidates,
                });
            }
        }

        // Tier 3: Global fuzzy
        if let Some(defs) = self.symbols.lookup_global(name) {
            // Both conditions are required for a safe global callable match.
            let exported: Vec<_> = defs
                .iter()
                .filter(|d| d.is_exported && compatible_languages(from_file, &d.file_path))
                .filter(|d| {
                    !matches!(
                        d.symbol_type,
                        crate::graph::NodeLabel::Const | crate::graph::NodeLabel::Property
                    )
                })
                .cloned()
                .collect();
            if !exported.is_empty() {
                return Some(TieredCandidates {
                    tier: ResolutionTier::Global,
                    candidates: exported,
                });
            }
        }

        None
    }

    pub fn resolve_module_export(
        &self,
        module_file: &str,
        name: &str,
        visited: &mut HashSet<(String, String)>,
    ) -> Vec<std::sync::Arc<crate::symbol::SymbolDefinition>> {
        if !visited.insert((module_file.to_string(), name.to_string())) {
            return Vec::new();
        }

        let mut candidates = Vec::new();
        if let Some(defs) = self.symbols.lookup_in_file(module_file, name) {
            candidates.extend(defs.iter().cloned());
        }

        if let Some(re_exports) = self.re_export_map.get(module_file) {
            for re_export in re_exports {
                match (&re_export.local_name, &re_export.exported_name) {
                    (Some(local), Some(exported)) if local == name => {
                        if re_export.source_path == module_file {
                            if let Some(binding) = self
                                .named_import_map
                                .get(module_file)
                                .and_then(|bindings| bindings.get(exported))
                            {
                                candidates.extend(self.resolve_module_export(
                                    &binding.source_path,
                                    &binding.exported_name,
                                    visited,
                                ));
                                continue;
                            }
                        }
                        candidates.extend(self.resolve_module_export(
                            &re_export.source_path,
                            exported,
                            visited,
                        ));
                    }
                    (None, None) => {
                        candidates.extend(self.resolve_module_export(
                            &re_export.source_path,
                            name,
                            visited,
                        ));
                    }
                    _ => {}
                }
            }
        }

        dedupe_candidates(&mut candidates);
        candidates
    }

    /// Resolution statistics.
    pub fn stats(&self) -> ResolutionStats {
        ResolutionStats {
            cache_hits: self.cache_hits,
            cache_misses: self.cache_misses,
        }
    }
}

// Fuzzy resolution needs a language boundary; explicit imports remain authoritative.
fn compatible_languages(from: &str, to: &str) -> bool {
    use crate::config::languages::SupportedLanguage as L;
    match (L::from_filename(from), L::from_filename(to)) {
        (Some(a), Some(b)) if a == b => true,
        (Some(L::JavaScript | L::TypeScript), Some(L::JavaScript | L::TypeScript)) => true,
        (Some(L::C | L::CPlusPlus), Some(L::C | L::CPlusPlus)) => true,
        (Some(L::CSharp | L::Razor), Some(L::CSharp | L::Razor)) => true,
        (Some(_), Some(_)) => false,
        _ => true,
    }
}

fn dedupe_candidates(candidates: &mut Vec<std::sync::Arc<crate::symbol::SymbolDefinition>>) {
    let mut seen = HashSet::new();
    candidates.retain(|candidate| seen.insert(candidate.node_id.clone()));
}

fn is_js_ts_file(path: &str) -> bool {
    matches!(
        path.to_ascii_lowercase().rsplit('.').next(),
        Some("js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts")
    )
}

#[derive(Debug, Clone)]
pub struct ResolutionStats {
    pub cache_hits: u64,
    pub cache_misses: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::types::NodeLabel;
    use crate::symbol::{SymbolDefinition, SymbolTable};

    fn make_def(
        node_id: &str,
        file_path: &str,
        symbol_type: NodeLabel,
        exported: bool,
    ) -> SymbolDefinition {
        SymbolDefinition {
            node_id: node_id.to_string(),
            file_path: file_path.to_string(),
            symbol_type,
            parameter_count: None,
            required_parameter_count: None,
            parameter_types: None,
            return_type: None,
            declared_type: None,
            owner_id: None,
            is_exported: exported,
        }
    }

    #[test]
    fn global_resolution_does_not_cross_language_families() {
        let mut symbols = SymbolTable::new();
        symbols.add(
            "c".into(),
            make_def("Function:go:c", "colors.go", NodeLabel::Function, true),
        );
        symbols.add(
            "c".into(),
            make_def("Function:js:c", "helper.ts", NodeLabel::Function, true),
        );
        symbols.add(
            "Error".into(),
            make_def("Function:go:Error", "colors.go", NodeLabel::Function, true),
        );
        let imports = ImportMap::new();
        let packages = PackageMap::new();
        let named = NamedImportMap::new();
        let reexports = ReExportMap::new();
        let aliases = ModuleAliasMap::new();
        let mut ctx =
            ResolutionContext::new(&symbols, &imports, &packages, &named, &reexports, &aliases);
        let resolved = ctx.resolve("c", "livereload.js").unwrap();
        assert_eq!(resolved.candidates.len(), 1);
        assert_eq!(resolved.candidates[0].file_path, "helper.ts");
        assert!(ctx.resolve("Error", "livereload.js").is_none());
    }

    #[test]
    fn test_global_resolution_excludes_const_and_property() {
        let mut symbols = SymbolTable::new();
        for label in [NodeLabel::Const, NodeLabel::Property] {
            symbols.add("data".into(), make_def("data", "config.py", label, true));
            symbols.add("shared".into(), make_def("data", "config.py", label, true));
        }
        symbols.add(
            "shared".into(),
            make_def("function", "library.py", NodeLabel::Function, true),
        );
        let imports = ImportMap::new();
        let packages = PackageMap::new();
        let named = NamedImportMap::new();
        let re_exports = ReExportMap::new();
        let aliases = ModuleAliasMap::new();
        let mut ctx =
            ResolutionContext::new(&symbols, &imports, &packages, &named, &re_exports, &aliases);
        assert!(ctx.resolve("data", "app.py").is_none());
        let resolved = ctx.resolve("shared", "app.py").unwrap();
        assert_eq!(resolved.tier, ResolutionTier::Global);
        assert_eq!(resolved.candidates.len(), 1);
        assert_eq!(resolved.candidates[0].symbol_type, NodeLabel::Function);
    }

    #[test]
    fn test_mts_cts_member_alias_resolves_callable_target() {
        for file in ["app.mts", "app.cts"] {
            let mut symbols = SymbolTable::new();
            symbols.add(
                "execute".into(),
                make_def("alias", file, NodeLabel::Const, false),
            );
            symbols.add(
                "run".into(),
                make_def("target", "api.ts", NodeLabel::Function, true),
            );
            let imports = ImportMap::new();
            let packages = PackageMap::new();
            let mut named = NamedImportMap::new();
            named.entry(file.into()).or_default().insert(
                "execute".into(),
                NamedImportBinding {
                    source_path: "api.ts".into(),
                    exported_name: "run".into(),
                    is_type_only: false,
                },
            );
            let re_exports = ReExportMap::new();
            let aliases = ModuleAliasMap::new();
            let mut ctx = ResolutionContext::new(
                &symbols,
                &imports,
                &packages,
                &named,
                &re_exports,
                &aliases,
            );
            let resolved = ctx.resolve("execute", file).unwrap();
            assert_eq!(resolved.tier, ResolutionTier::NamedImport, "{file}");
            assert_eq!(resolved.candidates[0].node_id, "target");
        }
    }

    #[test]
    fn test_lexical_resolution_skips_same_file_properties() {
        for (file, js_ts) in [
            ("config.js", true),
            ("config.ts", true),
            ("config.py", false),
        ] {
            let mut symbols = SymbolTable::new();
            // `compute` (imported) and `scale`: only an object key here.
            // `handler`: a method here. `Widget`: an object key and a class.
            for (name, id, label) in [
                ("compute", "key_compute", NodeLabel::Property),
                ("scale", "key_scale", NodeLabel::Property),
                ("handler", "local_handler", NodeLabel::Method),
                ("Widget", "key_widget", NodeLabel::Property),
                ("Widget", "class_widget", NodeLabel::Class),
            ] {
                symbols.add(name.into(), make_def(id, file, label, false));
            }
            for name in ["compute", "scale", "handler"] {
                symbols.add(
                    name.into(),
                    make_def(
                        &format!("util_{name}"),
                        "util.ts",
                        NodeLabel::Function,
                        true,
                    ),
                );
            }
            let imports = ImportMap::new();
            let packages = PackageMap::new();
            let mut named = NamedImportMap::new();
            for name in ["compute", "handler"] {
                named.entry(file.into()).or_default().insert(
                    name.into(),
                    NamedImportBinding {
                        source_path: "util.ts".into(),
                        exported_name: name.into(),
                        is_type_only: false,
                    },
                );
            }
            let re_exports = ReExportMap::new();
            let aliases = ModuleAliasMap::new();
            let mut ctx = ResolutionContext::new(
                &symbols,
                &imports,
                &packages,
                &named,
                &re_exports,
                &aliases,
            );
            fn lexical(
                ctx: &mut ResolutionContext<'_>,
                name: &str,
                file: &str,
            ) -> (ResolutionTier, Vec<String>) {
                let resolved = ctx.resolve_lexical(name, file).unwrap();
                let ids = resolved
                    .candidates
                    .iter()
                    .map(|c| c.node_id.clone())
                    .collect();
                (resolved.tier, ids)
            }

            // A member name keeps the same-file property (`this.compute()`).
            let member = ctx.resolve("compute", file).unwrap();
            assert_eq!(member.tier, ResolutionTier::SameFile, "{file}");
            assert_eq!(member.candidates[0].node_id, "key_compute", "{file}");

            if js_ts {
                // Imported name: follow the import.
                assert_eq!(
                    lexical(&mut ctx, "compute", file),
                    (
                        ResolutionTier::NamedImport,
                        vec!["util_compute".to_string()]
                    ),
                    "{file}"
                );
                // No import: no name-only guess, though the global tier
                // would match util_scale.
                assert_eq!(
                    ctx.resolve("scale", file).unwrap().tier,
                    ResolutionTier::SameFile,
                    "{file}"
                );
                assert!(ctx.resolve_lexical("scale", file).is_none(), "{file}");
                // Same-file class next to a homonymous key: the class only.
                assert_eq!(
                    lexical(&mut ctx, "Widget", file),
                    (ResolutionTier::SameFile, vec!["class_widget".to_string()]),
                    "{file}"
                );
            } else {
                // Other languages keep the plain resolution.
                assert_eq!(
                    lexical(&mut ctx, "compute", file).0,
                    ResolutionTier::SameFile,
                    "{file}"
                );
                assert_eq!(lexical(&mut ctx, "Widget", file).1.len(), 2, "{file}");
            }

            // A callable same-file definition is not overridden.
            assert_eq!(
                lexical(&mut ctx, "handler", file),
                (ResolutionTier::SameFile, vec!["local_handler".to_string()]),
                "{file}"
            );
        }
    }

    #[test]
    fn test_same_file_resolution() {
        let mut symbols = SymbolTable::new();
        symbols.add(
            "foo".to_string(),
            make_def("Function:a:foo", "a.ts", NodeLabel::Function, true),
        );

        let import_map = ImportMap::new();
        let package_map = PackageMap::new();
        let named_map = NamedImportMap::new();
        let re_export_map = ReExportMap::new();
        let alias_map = ModuleAliasMap::new();

        let mut ctx = ResolutionContext::new(
            &symbols,
            &import_map,
            &package_map,
            &named_map,
            &re_export_map,
            &alias_map,
        );

        let result = ctx.resolve("foo", "a.ts").unwrap();
        assert_eq!(result.tier, ResolutionTier::SameFile);
        assert_eq!(result.candidates.len(), 1);
    }

    #[test]
    fn test_named_import_resolution() {
        let mut symbols = SymbolTable::new();
        symbols.add(
            "User".to_string(),
            make_def("Class:models:User", "models.ts", NodeLabel::Class, true),
        );

        let import_map = ImportMap::new();
        let package_map = PackageMap::new();
        let mut named_map = NamedImportMap::new();
        named_map.entry("app.ts".to_string()).or_default().insert(
            "User".to_string(),
            NamedImportBinding {
                source_path: "models.ts".to_string(),
                exported_name: "User".to_string(),
                is_type_only: false,
            },
        );
        let alias_map = ModuleAliasMap::new();
        let re_export_map = ReExportMap::new();

        let mut ctx = ResolutionContext::new(
            &symbols,
            &import_map,
            &package_map,
            &named_map,
            &re_export_map,
            &alias_map,
        );

        let result = ctx.resolve("User", "app.ts").unwrap();
        assert_eq!(result.tier, ResolutionTier::NamedImport);
    }

    #[test]
    fn test_named_import_resolves_through_named_re_export() {
        let mut symbols = SymbolTable::new();
        symbols.add(
            "User".to_string(),
            make_def("Class:models:User", "models.ts", NodeLabel::Class, true),
        );

        let import_map = ImportMap::new();
        let package_map = PackageMap::new();
        let mut named_map = NamedImportMap::new();
        named_map.entry("app.ts".to_string()).or_default().insert(
            "User".to_string(),
            NamedImportBinding {
                source_path: "index.ts".to_string(),
                exported_name: "User".to_string(),
                is_type_only: false,
            },
        );
        let mut re_export_map = ReExportMap::new();
        re_export_map
            .entry("index.ts".to_string())
            .or_default()
            .push(ReExportBinding {
                source_path: "models.ts".to_string(),
                local_name: Some("User".to_string()),
                exported_name: Some("User".to_string()),
                is_type_only: false,
            });
        let alias_map = ModuleAliasMap::new();

        let mut ctx = ResolutionContext::new(
            &symbols,
            &import_map,
            &package_map,
            &named_map,
            &re_export_map,
            &alias_map,
        );

        let result = ctx.resolve("User", "app.ts").unwrap();
        assert_eq!(result.tier, ResolutionTier::NamedImport);
        assert_eq!(result.candidates[0].file_path, "models.ts");
    }

    #[test]
    fn test_named_import_resolves_through_wildcard_re_export() {
        let mut symbols = SymbolTable::new();
        symbols.add(
            "User".to_string(),
            make_def("Class:models:User", "models.ts", NodeLabel::Class, true),
        );

        let import_map = ImportMap::new();
        let package_map = PackageMap::new();
        let mut named_map = NamedImportMap::new();
        named_map.entry("app.ts".to_string()).or_default().insert(
            "User".to_string(),
            NamedImportBinding {
                source_path: "index.ts".to_string(),
                exported_name: "User".to_string(),
                is_type_only: false,
            },
        );
        let mut re_export_map = ReExportMap::new();
        re_export_map
            .entry("index.ts".to_string())
            .or_default()
            .push(ReExportBinding {
                source_path: "models.ts".to_string(),
                local_name: None,
                exported_name: None,
                is_type_only: false,
            });
        let alias_map = ModuleAliasMap::new();

        let mut ctx = ResolutionContext::new(
            &symbols,
            &import_map,
            &package_map,
            &named_map,
            &re_export_map,
            &alias_map,
        );

        let result = ctx.resolve("User", "app.ts").unwrap();
        assert_eq!(result.tier, ResolutionTier::NamedImport);
        assert_eq!(result.candidates[0].file_path, "models.ts");
    }

    #[test]
    fn test_named_import_resolves_default_export_alias() {
        let mut symbols = SymbolTable::new();
        symbols.add(
            "runTask".to_string(),
            make_def(
                "Function:task:runTask",
                "task.ts",
                NodeLabel::Function,
                true,
            ),
        );

        let import_map = ImportMap::new();
        let package_map = PackageMap::new();
        let mut named_map = NamedImportMap::new();
        named_map.entry("app.ts".to_string()).or_default().insert(
            "task".to_string(),
            NamedImportBinding {
                source_path: "task.ts".to_string(),
                exported_name: "default".to_string(),
                is_type_only: false,
            },
        );
        let mut re_export_map = ReExportMap::new();
        re_export_map
            .entry("task.ts".to_string())
            .or_default()
            .push(ReExportBinding {
                source_path: "task.ts".to_string(),
                local_name: Some("default".to_string()),
                exported_name: Some("runTask".to_string()),
                is_type_only: false,
            });
        let alias_map = ModuleAliasMap::new();

        let mut ctx = ResolutionContext::new(
            &symbols,
            &import_map,
            &package_map,
            &named_map,
            &re_export_map,
            &alias_map,
        );

        let result = ctx.resolve("task", "app.ts").unwrap();
        assert_eq!(result.tier, ResolutionTier::NamedImport);
        assert_eq!(result.candidates[0].file_path, "task.ts");
        assert_eq!(result.candidates[0].node_id, "Function:task:runTask");
    }

    #[test]
    fn test_named_import_resolves_default_re_export_alias() {
        let mut symbols = SymbolTable::new();
        symbols.add(
            "runTask".to_string(),
            make_def(
                "Function:task:runTask",
                "task.ts",
                NodeLabel::Function,
                true,
            ),
        );

        let import_map = ImportMap::new();
        let package_map = PackageMap::new();
        let mut named_map = NamedImportMap::new();
        named_map.entry("app.ts".to_string()).or_default().insert(
            "runTask".to_string(),
            NamedImportBinding {
                source_path: "index.ts".to_string(),
                exported_name: "runTask".to_string(),
                is_type_only: false,
            },
        );
        let mut re_export_map = ReExportMap::new();
        re_export_map
            .entry("index.ts".to_string())
            .or_default()
            .push(ReExportBinding {
                source_path: "task.ts".to_string(),
                local_name: Some("runTask".to_string()),
                exported_name: Some("default".to_string()),
                is_type_only: false,
            });
        re_export_map
            .entry("task.ts".to_string())
            .or_default()
            .push(ReExportBinding {
                source_path: "task.ts".to_string(),
                local_name: Some("default".to_string()),
                exported_name: Some("runTask".to_string()),
                is_type_only: false,
            });
        let alias_map = ModuleAliasMap::new();

        let mut ctx = ResolutionContext::new(
            &symbols,
            &import_map,
            &package_map,
            &named_map,
            &re_export_map,
            &alias_map,
        );

        let result = ctx.resolve("runTask", "app.ts").unwrap();
        assert_eq!(result.tier, ResolutionTier::NamedImport);
        assert_eq!(result.candidates[0].file_path, "task.ts");
        assert_eq!(result.candidates[0].node_id, "Function:task:runTask");
    }

    #[test]
    fn test_named_import_resolves_local_import_re_export() {
        let mut symbols = SymbolTable::new();
        symbols.add(
            "runTask".to_string(),
            make_def(
                "Function:task:runTask",
                "task.ts",
                NodeLabel::Function,
                true,
            ),
        );

        let import_map = ImportMap::new();
        let package_map = PackageMap::new();
        let mut named_map = NamedImportMap::new();
        named_map.entry("app.ts".to_string()).or_default().insert(
            "runTask".to_string(),
            NamedImportBinding {
                source_path: "index.ts".to_string(),
                exported_name: "runTask".to_string(),
                is_type_only: false,
            },
        );
        named_map.entry("index.ts".to_string()).or_default().insert(
            "runTask".to_string(),
            NamedImportBinding {
                source_path: "task.ts".to_string(),
                exported_name: "runTask".to_string(),
                is_type_only: false,
            },
        );
        let mut re_export_map = ReExportMap::new();
        re_export_map
            .entry("index.ts".to_string())
            .or_default()
            .push(ReExportBinding {
                source_path: "index.ts".to_string(),
                local_name: Some("runTask".to_string()),
                exported_name: Some("runTask".to_string()),
                is_type_only: false,
            });
        let alias_map = ModuleAliasMap::new();

        let mut ctx = ResolutionContext::new(
            &symbols,
            &import_map,
            &package_map,
            &named_map,
            &re_export_map,
            &alias_map,
        );

        let result = ctx.resolve("runTask", "app.ts").unwrap();
        assert_eq!(result.tier, ResolutionTier::NamedImport);
        assert_eq!(result.candidates[0].file_path, "task.ts");
        assert_eq!(result.candidates[0].node_id, "Function:task:runTask");
    }

    #[test]
    fn import_scoped_candidate_order_is_stable() {
        let mut symbols = SymbolTable::new();
        for file in ["a.ts", "z.ts"] {
            symbols.add(
                "destroy".into(),
                make_def(
                    &format!("Method:{file}:destroy"),
                    file,
                    NodeLabel::Method,
                    true,
                ),
            );
        }
        let packages = PackageMap::new();
        let named = NamedImportMap::new();
        let re_exports = ReExportMap::new();
        let aliases = ModuleAliasMap::new();
        for _ in 0..32 {
            let imports = ImportMap::from([(
                "main.ts".into(),
                HashSet::from(["z.ts".into(), "a.ts".into()]),
            )]);
            let mut context = ResolutionContext::new(
                &symbols,
                &imports,
                &packages,
                &named,
                &re_exports,
                &aliases,
            );
            let result = context.resolve("destroy", "main.ts").unwrap();
            assert_eq!(result.tier, ResolutionTier::ImportScoped);
            let ids: Vec<_> = result
                .candidates
                .iter()
                .map(|c| c.node_id.as_str())
                .collect();
            assert_eq!(ids, ["Method:a.ts:destroy", "Method:z.ts:destroy"]);
        }
    }

    #[test]
    fn test_import_scoped_resolution() {
        let mut symbols = SymbolTable::new();
        symbols.add(
            "helper".to_string(),
            make_def(
                "Function:utils:helper",
                "utils.ts",
                NodeLabel::Function,
                true,
            ),
        );

        let mut import_map = ImportMap::new();
        import_map
            .entry("main.ts".to_string())
            .or_default()
            .insert("utils.ts".to_string());

        let package_map = PackageMap::new();
        let named_map = NamedImportMap::new();
        let re_export_map = ReExportMap::new();
        let alias_map = ModuleAliasMap::new();

        let mut ctx = ResolutionContext::new(
            &symbols,
            &import_map,
            &package_map,
            &named_map,
            &re_export_map,
            &alias_map,
        );

        let result = ctx.resolve("helper", "main.ts").unwrap();
        assert_eq!(result.tier, ResolutionTier::ImportScoped);
    }

    #[test]
    fn test_global_resolution() {
        let mut symbols = SymbolTable::new();
        symbols.add(
            "globalFn".to_string(),
            make_def("Function:x:globalFn", "x.ts", NodeLabel::Function, true),
        );

        let import_map = ImportMap::new();
        let package_map = PackageMap::new();
        let named_map = NamedImportMap::new();
        let re_export_map = ReExportMap::new();
        let alias_map = ModuleAliasMap::new();

        let mut ctx = ResolutionContext::new(
            &symbols,
            &import_map,
            &package_map,
            &named_map,
            &re_export_map,
            &alias_map,
        );

        let result = ctx.resolve("globalFn", "other.ts").unwrap();
        assert_eq!(result.tier, ResolutionTier::Global);
    }

    #[test]
    fn test_cache_works() {
        let mut symbols = SymbolTable::new();
        symbols.add(
            "foo".to_string(),
            make_def("f1", "a.ts", NodeLabel::Function, true),
        );

        let import_map = ImportMap::new();
        let package_map = PackageMap::new();
        let named_map = NamedImportMap::new();
        let re_export_map = ReExportMap::new();
        let alias_map = ModuleAliasMap::new();

        let mut ctx = ResolutionContext::new(
            &symbols,
            &import_map,
            &package_map,
            &named_map,
            &re_export_map,
            &alias_map,
        );

        ctx.enable_cache("a.ts");
        ctx.resolve("foo", "a.ts");
        ctx.resolve("foo", "a.ts"); // Should hit cache

        let stats = ctx.stats();
        assert_eq!(stats.cache_hits, 1);
        assert_eq!(stats.cache_misses, 1);
    }
}
