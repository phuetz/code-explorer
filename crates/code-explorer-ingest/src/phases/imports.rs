use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use code_explorer_core::config::languages::SupportedLanguage;
use code_explorer_core::graph::types::*;
use code_explorer_core::graph::KnowledgeGraph;
use code_explorer_core::id::generate_id;
use code_explorer_core::resolution::types::*;
use code_explorer_core::symbol::SymbolTable;
use serde_json::Value;
use tree_sitter::Parser;

use code_explorer_lang::import_resolvers::types::{
    ImportConfigs, ImportResult, ResolveCtx, SuffixIndex,
};
use code_explorer_lang::registry::get_provider;

use crate::phases::parsing::ExtractedData;
use crate::phases::structure::FileEntry;
use crate::IngestError;

pub(crate) const TYPING_ONLY_IMPORT: &str = "type_only";

/// Resolve all imports and build dependency maps.
pub fn resolve_imports(
    graph: &mut KnowledgeGraph,
    repo_path: &Path,
    files: &[FileEntry],
    extracted: &ExtractedData,
    _symbol_table: &SymbolTable,
) -> Result<
    (
        ImportMap,
        NamedImportMap,
        ReExportMap,
        PackageMap,
        ModuleAliasMap,
    ),
    IngestError,
> {
    // Build file path sets and suffix index
    let all_paths: Vec<String> = files.iter().map(|f| f.path.clone()).collect();
    let all_set: HashSet<String> = all_paths.iter().cloned().collect();
    // Lower-cased copy used by case-insensitive resolvers (e.g. Windows where
    // `Controllers/HomeController.cs` may be referenced as `controllers/...`).
    // The SuffixIndex itself stores both case-sensitive and case-insensitive
    // entries internally, so it builds from `(all_paths, all_paths)` as before.
    // The ResolveCtx now exposes a properly lowercased `normalized_file_list`
    // so resolvers that key off it directly behave correctly.
    let normalized_paths: Vec<String> = all_paths.iter().map(|p| p.to_lowercase()).collect();
    let suffix_index = SuffixIndex::build(&all_paths, &all_paths);
    let configs = build_import_configs(repo_path);

    let ctx = ResolveCtx {
        all_file_paths: &all_set,
        all_file_list: &all_paths,
        normalized_file_list: &normalized_paths,
        suffix_index: &suffix_index,
        configs: &configs,
    };

    let mut import_map: ImportMap = HashMap::new();
    let mut named_import_map: NamedImportMap = HashMap::new();
    let mut re_export_map: ReExportMap = HashMap::new();
    let mut package_map: PackageMap = HashMap::new();
    let mut module_alias_map: ModuleAliasMap = HashMap::new();

    add_local_export_aliases(files, &mut re_export_map);

    if !extracted.legacy.is_empty() {
        for (source, target) in
            super::parsing::legacy::resolve_imports(&extracted.legacy, files, repo_path)
        {
            graph.add_relationship(super::parsing::legacy::edge(
                &generate_id("File", &source),
                &generate_id("File", &target),
                RelationshipType::Imports,
                "legacy scoped dependency".into(),
            ));
            import_map.entry(source).or_default().insert(target);
        }
    }

    // Process each extracted import
    for imp in &extracted.imports {
        let lang = SupportedLanguage::from_filename(&imp.file_path);
        let lang = match lang {
            Some(l) => l,
            None => continue,
        };
        let provider = get_provider(lang);

        // Resolve the import path
        let result = provider.resolve_import(&imp.raw_import_path, &imp.file_path, &ctx);

        match result {
            ImportResult::Files(resolved_files) => {
                for resolved in &resolved_files {
                    import_map
                        .entry(imp.file_path.clone())
                        .or_default()
                        .insert(resolved.clone());

                    // Create IMPORTS edge
                    let source_id = generate_id("File", &imp.file_path);
                    let target_id = generate_id("File", resolved);
                    let edge_id = format!("imports_{}_{}", source_id, target_id);
                    if imp.type_only
                        && graph
                            .get_relationship(&edge_id)
                            .is_some_and(|existing| existing.reason != TYPING_ONLY_IMPORT)
                    {
                        continue;
                    }
                    graph.add_relationship(GraphRelationship {
                        id: edge_id,
                        source_id,
                        target_id,
                        rel_type: RelationshipType::Imports,
                        confidence: 0.9,
                        reason: if imp.type_only {
                            TYPING_ONLY_IMPORT
                        } else {
                            "resolved"
                        }
                        .into(),
                        step: None,
                    });
                }

                // Extract named bindings
                let binding_text = imp.binding_text.as_deref().unwrap_or(&imp.raw_import_path);
                // Python imports bind attributes on their containing module,
                // including package __init__.py reexports (and aliased chains).
                let is_re_export = is_re_export_statement(binding_text)
                    || (lang == SupportedLanguage::Python
                        && binding_text.trim_start().starts_with("from "));
                if let Some(bindings) = provider.extract_named_bindings(binding_text) {
                    for binding in bindings {
                        if let Some(first_file) = resolved_files.first() {
                            let local_name = binding.local.clone();
                            let exported_name = binding.exported.clone();
                            if binding.is_module_alias {
                                if binding.is_type_only {
                                    named_import_map
                                        .entry(imp.file_path.clone())
                                        .or_default()
                                        .insert(
                                            local_name.clone(),
                                            NamedImportBinding {
                                                source_path: first_file.clone(),
                                                exported_name: exported_name.clone(),
                                                is_type_only: true,
                                            },
                                        );

                                    if is_re_export {
                                        re_export_map
                                            .entry(imp.file_path.clone())
                                            .or_default()
                                            .push(ReExportBinding {
                                                source_path: first_file.clone(),
                                                local_name: Some(local_name),
                                                exported_name: Some(exported_name),
                                                is_type_only: true,
                                            });
                                    }
                                } else {
                                    module_alias_map
                                        .entry(imp.file_path.clone())
                                        .or_default()
                                        .insert(local_name, first_file.clone());
                                }
                                continue;
                            }

                            named_import_map
                                .entry(imp.file_path.clone())
                                .or_default()
                                .insert(
                                    local_name.clone(),
                                    NamedImportBinding {
                                        source_path: first_file.clone(),
                                        exported_name: exported_name.clone(),
                                        is_type_only: binding.is_type_only,
                                    },
                                );

                            if is_re_export {
                                re_export_map
                                    .entry(imp.file_path.clone())
                                    .or_default()
                                    .push(ReExportBinding {
                                        source_path: first_file.clone(),
                                        local_name: Some(local_name),
                                        exported_name: Some(exported_name),
                                        is_type_only: binding.is_type_only
                                            || is_type_only_re_export_statement(binding_text),
                                    });
                            }
                        }
                    }
                } else if is_re_export && is_wildcard_re_export_statement(binding_text) {
                    for resolved in &resolved_files {
                        re_export_map
                            .entry(imp.file_path.clone())
                            .or_default()
                            .push(ReExportBinding {
                                source_path: resolved.clone(),
                                local_name: None,
                                exported_name: None,
                                is_type_only: is_type_only_re_export_statement(binding_text),
                            });
                    }
                }
            }
            ImportResult::Package {
                files: pkg_files,
                dir_suffix,
            } => {
                for f in &pkg_files {
                    import_map
                        .entry(imp.file_path.clone())
                        .or_default()
                        .insert(f.clone());
                }
                package_map
                    .entry(imp.file_path.clone())
                    .or_default()
                    .insert(dir_suffix);
            }
            ImportResult::Unresolved => {
                // Skip unresolved imports
            }
        }
    }

    propagate_script_re_exported_module_aliases(
        &named_import_map,
        &re_export_map,
        &mut module_alias_map,
    );

    Ok((
        import_map,
        named_import_map,
        re_export_map,
        package_map,
        module_alias_map,
    ))
}

fn is_re_export_statement(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with("export ") && trimmed.contains(" from ")
}

fn is_wildcard_re_export_statement(text: &str) -> bool {
    let trimmed = text.trim_start();
    trimmed.starts_with("export *") || trimmed.starts_with("export type *")
}

fn is_type_only_re_export_statement(text: &str) -> bool {
    text.trim_start().starts_with("export type ")
}

fn propagate_script_re_exported_module_aliases(
    named_import_map: &NamedImportMap,
    re_export_map: &ReExportMap,
    module_alias_map: &mut ModuleAliasMap,
) {
    for _ in 0..16 {
        let snapshot = module_alias_map.clone();
        let mut additions = Vec::new();

        for (file_path, bindings) in named_import_map {
            if !is_script_language_file(file_path) {
                continue;
            }

            for (local_name, binding) in bindings {
                if let Some(target_file) = snapshot
                    .get(&binding.source_path)
                    .and_then(|aliases| aliases.get(&binding.exported_name))
                {
                    additions.push((file_path.clone(), local_name.clone(), target_file.clone()));
                }
            }
        }

        for (file_path, re_exports) in re_export_map {
            if !is_script_language_file(file_path) {
                continue;
            }

            for re_export in re_exports {
                let (Some(local_name), Some(exported_name)) =
                    (&re_export.local_name, &re_export.exported_name)
                else {
                    continue;
                };

                if let Some(target_file) = snapshot
                    .get(&re_export.source_path)
                    .and_then(|aliases| aliases.get(exported_name))
                {
                    additions.push((file_path.clone(), local_name.clone(), target_file.clone()));
                }
            }
        }

        let mut changed = false;
        for (file_path, alias, target_file) in additions {
            let aliases = module_alias_map.entry(file_path).or_default();
            if let std::collections::hash_map::Entry::Vacant(e) = aliases.entry(alias) {
                e.insert(target_file);
                changed = true;
            }
        }

        if !changed {
            break;
        }
    }
}

fn is_script_language_file(file_path: &str) -> bool {
    matches!(
        SupportedLanguage::from_filename(file_path),
        Some(SupportedLanguage::JavaScript | SupportedLanguage::TypeScript)
    )
}

fn add_local_export_aliases(files: &[FileEntry], re_export_map: &mut ReExportMap) {
    for file in files {
        let Some(lang @ (SupportedLanguage::JavaScript | SupportedLanguage::TypeScript)) =
            SupportedLanguage::from_filename(&file.path)
        else {
            continue;
        };

        let ts_language = crate::grammar::get_language_for_file(lang, &file.path);
        let mut parser = Parser::new();
        if parser.set_language(&ts_language).is_err() {
            continue;
        }
        let Some(tree) = parser.parse(&file.content, None) else {
            continue;
        };

        let mut local_object_aliases = HashMap::new();
        collect_local_object_member_aliases(
            tree.root_node(),
            file.content.as_bytes(),
            &mut local_object_aliases,
        );

        collect_local_export_aliases(
            tree.root_node(),
            file.content.as_bytes(),
            &file.path,
            re_export_map,
            &local_object_aliases,
        );
    }
}

fn collect_local_object_member_aliases(
    node: tree_sitter::Node,
    content: &[u8],
    aliases: &mut HashMap<String, Vec<(String, String)>>,
) {
    if node.kind() == "variable_declarator" && is_top_level_variable_declarator(node) {
        if let (Some(name_node), Some(value_node)) = (
            node.child_by_field_name("name"),
            node.child_by_field_name("value"),
        ) {
            if name_node.kind() == "identifier" && value_node.kind() == "object" {
                if let (Ok(name), Ok(value_text)) =
                    (name_node.utf8_text(content), value_node.utf8_text(content))
                {
                    if let Some(inner) = extract_balanced_brace_content(value_text.trim()) {
                        let members: Vec<(String, String)> = split_ts_top_level_commas(inner)
                            .into_iter()
                            .filter_map(extract_default_object_member_alias)
                            .collect();
                        if !members.is_empty() {
                            aliases.insert(name.to_string(), members);
                        }
                    }
                }
            }
        }
    }

    for idx in 0..node.child_count() {
        if let Some(child) = node.child(idx) {
            collect_local_object_member_aliases(child, content, aliases);
        }
    }
}

fn is_top_level_variable_declarator(node: tree_sitter::Node) -> bool {
    let mut current = node.parent();
    while let Some(parent) = current {
        match parent.kind() {
            "program" => return true,
            "statement_block" | "class_body" => return false,
            _ => current = parent.parent(),
        }
    }
    false
}

fn collect_local_export_aliases(
    node: tree_sitter::Node,
    content: &[u8],
    file_path: &str,
    re_export_map: &mut ReExportMap,
    local_object_aliases: &HashMap<String, Vec<(String, String)>>,
) {
    if node.kind() == "export_statement" {
        if let Ok(text) = node.utf8_text(content) {
            let export_aliases = extract_local_export_aliases(text);
            for (public_name, local_name) in &export_aliases {
                re_export_map
                    .entry(file_path.to_string())
                    .or_default()
                    .push(ReExportBinding {
                        source_path: file_path.to_string(),
                        local_name: Some(public_name.clone()),
                        exported_name: Some(local_name.clone()),
                        is_type_only: false,
                    });
            }

            for (public_name, local_name) in export_aliases {
                if let Some(members) = local_object_aliases.get(&local_name) {
                    for (member_public_name, member_local_name) in members {
                        re_export_map
                            .entry(file_path.to_string())
                            .or_default()
                            .push(ReExportBinding {
                                source_path: file_path.to_string(),
                                local_name: Some(format!("{public_name}.{member_public_name}")),
                                exported_name: Some(member_local_name.clone()),
                                is_type_only: false,
                            });
                    }
                }
            }
        }
    }

    for idx in 0..node.child_count() {
        if let Some(child) = node.child(idx) {
            collect_local_export_aliases(
                child,
                content,
                file_path,
                re_export_map,
                local_object_aliases,
            );
        }
    }
}

fn extract_local_export_aliases(text: &str) -> Vec<(String, String)> {
    let trimmed = text.trim();
    let mut aliases = Vec::new();

    if let Some(local_name) = extract_default_export_local_name(trimmed) {
        aliases.push(("default".to_string(), local_name));
    }

    for (public_name, local_name) in extract_default_object_export_aliases(trimmed) {
        aliases.push((format!("default.{public_name}"), local_name));
    }

    for (object_name, public_name, local_name) in extract_named_object_export_aliases(trimmed) {
        aliases.push((format!("{object_name}.{public_name}"), local_name));
    }

    if trimmed.starts_with("export {") && !trimmed.contains(" from ") {
        if let Some(bindings) = code_explorer_lang::named_bindings::typescript::extract(trimmed) {
            for binding in bindings {
                aliases.push((binding.local, binding.exported));
            }
        }
    }

    aliases
}

fn extract_named_object_export_aliases(text: &str) -> Vec<(String, String, String)> {
    let Some(rest) = text.strip_prefix("export") else {
        return Vec::new();
    };
    let rest = rest.trim_start();
    if rest.starts_with("default") || rest.starts_with("type ") {
        return Vec::new();
    }
    let rest = rest
        .strip_prefix("const ")
        .or_else(|| rest.strip_prefix("let "))
        .or_else(|| rest.strip_prefix("var "))
        .map(str::trim_start);
    let Some(rest) = rest else {
        return Vec::new();
    };

    let Some(object_name) = take_leading_identifier(rest) else {
        return Vec::new();
    };
    let after_name = rest[object_name.len()..].trim_start();
    let Some(equals_pos) = find_ts_top_level_equals(after_name) else {
        return Vec::new();
    };
    let after_equals = after_name[equals_pos + 1..].trim_start();
    if !after_equals.starts_with('{') {
        return Vec::new();
    }

    let Some(inner) = extract_balanced_brace_content(after_equals) else {
        return Vec::new();
    };

    split_ts_top_level_commas(inner)
        .into_iter()
        .filter_map(extract_default_object_member_alias)
        .map(|(public_name, local_name)| (object_name.clone(), public_name, local_name))
        .collect()
}

fn extract_default_object_export_aliases(text: &str) -> Vec<(String, String)> {
    let Some(rest) = text.strip_prefix("export") else {
        return Vec::new();
    };
    let Some(rest) = rest.trim_start().strip_prefix("default") else {
        return Vec::new();
    };
    let rest = strip_leading_ts_modifiers(rest);
    if !rest.starts_with('{') {
        return Vec::new();
    }

    let Some(inner) = extract_balanced_brace_content(rest) else {
        return Vec::new();
    };

    split_ts_top_level_commas(inner)
        .into_iter()
        .filter_map(extract_default_object_member_alias)
        .collect()
}

fn extract_balanced_brace_content(text: &str) -> Option<&str> {
    if !text.starts_with('{') {
        return None;
    }

    let mut depth = 0i32;
    let mut in_string: Option<char> = None;
    let mut escaped = false;

    for (idx, ch) in text.char_indices() {
        if let Some(quote) = in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                in_string = None;
            }
            continue;
        }

        match ch {
            '\'' | '"' | '`' => in_string = Some(ch),
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return text.get(1..idx);
                }
            }
            _ => {}
        }
    }

    None
}

fn split_ts_top_level_commas(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut depth = 0i32;
    let mut in_string: Option<char> = None;
    let mut escaped = false;

    for (idx, ch) in text.char_indices() {
        if let Some(quote) = in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                in_string = None;
            }
            continue;
        }

        match ch {
            '\'' | '"' | '`' => in_string = Some(ch),
            '{' | '(' | '[' | '<' => depth += 1,
            '}' | ')' | ']' | '>' => depth = (depth - 1).max(0),
            ',' if depth == 0 => {
                parts.push(&text[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }

    if start < text.len() {
        parts.push(&text[start..]);
    }

    parts
}

fn extract_default_object_member_alias(part: &str) -> Option<(String, String)> {
    let part = part.trim();
    if part.is_empty() || part.starts_with("...") {
        return None;
    }

    if let Some(colon_pos) = find_ts_top_level_colon(part) {
        let public_name = normalize_ts_object_property_key(part[..colon_pos].trim())?;
        let value = part[colon_pos + 1..].trim();
        if is_default_object_function_value(value) {
            return Some((public_name.clone(), public_name));
        }

        let local_name = take_leading_identifier(value)?;
        let trailing = value[local_name.len()..].trim();
        if trailing.is_empty() {
            return Some((public_name, local_name));
        }
        return None;
    }

    let method_part = part
        .strip_prefix("async ")
        .map(str::trim_start)
        .unwrap_or(part)
        .trim_start_matches('*')
        .trim_start();

    if let Some(paren_pos) = method_part.find('(') {
        let public_name = normalize_ts_object_property_key(method_part[..paren_pos].trim())?;
        return Some((public_name.clone(), public_name));
    }

    let local_name = take_leading_identifier(part)?;
    let trailing = part[local_name.len()..].trim();
    if trailing.is_empty() {
        Some((local_name.clone(), local_name))
    } else {
        None
    }
}

fn find_ts_top_level_colon(text: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut in_string: Option<char> = None;
    let mut escaped = false;

    for (idx, ch) in text.char_indices() {
        if let Some(quote) = in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                in_string = None;
            }
            continue;
        }

        match ch {
            '\'' | '"' | '`' => in_string = Some(ch),
            '{' | '(' | '[' | '<' => depth += 1,
            '}' | ')' | ']' | '>' => depth = (depth - 1).max(0),
            ':' if depth == 0 => return Some(idx),
            _ => {}
        }
    }

    None
}

fn find_ts_top_level_equals(text: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut in_string: Option<char> = None;
    let mut escaped = false;

    for (idx, ch) in text.char_indices() {
        if let Some(quote) = in_string {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                in_string = None;
            }
            continue;
        }

        match ch {
            '\'' | '"' | '`' => in_string = Some(ch),
            '{' | '(' | '[' | '<' => depth += 1,
            '}' | ')' | ']' | '>' => depth = (depth - 1).max(0),
            '=' if depth == 0 && !text[idx + ch.len_utf8()..].starts_with('>') => {
                return Some(idx);
            }
            _ => {}
        }
    }

    None
}

fn normalize_ts_object_property_key(key: &str) -> Option<String> {
    let key = key.trim();
    let unquoted = key
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .or_else(|| {
            key.strip_prefix('\'')
                .and_then(|rest| rest.strip_suffix('\''))
        })
        .unwrap_or(key);
    let name = take_leading_identifier(unquoted)?;
    if name.len() == unquoted.trim().len() {
        Some(name)
    } else {
        None
    }
}

fn is_default_object_function_value(value: &str) -> bool {
    let value = strip_leading_ts_modifiers(value);
    value.starts_with("function") || value.contains("=>")
}

fn extract_default_export_local_name(text: &str) -> Option<String> {
    let rest = text.strip_prefix("export")?.trim_start();
    let rest = rest.strip_prefix("default")?.trim_start();
    if rest.starts_with('{') {
        return None;
    }

    let rest = strip_leading_ts_modifiers(rest);
    if let Some(after_function) = rest.strip_prefix("function") {
        return take_leading_identifier(after_function);
    }
    if let Some(after_class) = rest.strip_prefix("class") {
        return take_leading_identifier(after_class);
    }

    let local_name = take_leading_identifier(rest)?;
    let trailing = rest[local_name.len()..].trim();
    if trailing.is_empty() || trailing == ";" {
        Some(local_name)
    } else {
        None
    }
}

fn strip_leading_ts_modifiers(mut text: &str) -> &str {
    loop {
        let trimmed = text.trim_start();
        if let Some(rest) = trimmed.strip_prefix("async ") {
            text = rest;
        } else if let Some(rest) = trimmed.strip_prefix("abstract ") {
            text = rest;
        } else {
            return trimmed;
        }
    }
}

fn take_leading_identifier(text: &str) -> Option<String> {
    let text = text.trim_start().trim_start_matches('*').trim_start();
    let mut end = 0;
    let mut chars = text.char_indices();
    let (_, first) = chars.next()?;
    if !is_ts_identifier_start(first) {
        return None;
    }
    end += first.len_utf8();
    for (idx, ch) in chars {
        if !is_ts_identifier_continue(ch) {
            break;
        }
        end = idx + ch.len_utf8();
    }
    Some(text[..end].to_string())
}

fn is_ts_identifier_start(ch: char) -> bool {
    ch == '_' || ch == '$' || ch.is_ascii_alphabetic()
}

fn is_ts_identifier_continue(ch: char) -> bool {
    is_ts_identifier_start(ch) || ch.is_ascii_digit()
}

fn build_import_configs(repo_path: &Path) -> ImportConfigs {
    let mut configs = ImportConfigs::default();
    let mut ts_paths: HashMap<String, Vec<String>> = HashMap::new();

    for config_path in discover_ts_config_paths(repo_path) {
        let Some(value) = parse_json_like_file(&config_path) else {
            continue;
        };
        let Some(compiler_options) = value.get("compilerOptions").and_then(Value::as_object) else {
            continue;
        };

        let config_dir = config_path.parent().unwrap_or(repo_path);
        let base_url = compiler_options
            .get("baseUrl")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if configs.ts_base_url.is_none() {
            configs.ts_base_url = base_url
                .and_then(|base| normalize_config_path(repo_path, config_dir, None, base))
                .filter(|base| !base.is_empty() && base != ".");
        }

        let Some(paths) = compiler_options.get("paths").and_then(Value::as_object) else {
            continue;
        };

        for (pattern, targets) in paths {
            let Some(targets) = targets.as_array() else {
                continue;
            };
            let normalized_targets: Vec<String> = targets
                .iter()
                .filter_map(Value::as_str)
                .filter_map(|target| normalize_config_path(repo_path, config_dir, base_url, target))
                .collect();
            if !normalized_targets.is_empty() {
                ts_paths
                    .entry(pattern.clone())
                    .or_insert(normalized_targets);
            }
        }
    }

    if !ts_paths.is_empty() {
        configs.ts_paths = Some(ts_paths);
    }

    configs.workspace_packages = discover_workspace_packages(repo_path);
    configs
}

/// Source files tried before a published `dist/` path, then the published path.
const WORKSPACE_SOURCE_EXTS: &[&str] = &[".ts", ".tsx", ".mts", ".cts", ".js", ".mjs", ".cjs"];

/// Used when a package root has no export that is actually indexed.
const WORKSPACE_CONVENTIONAL: &[&str] = &[
    "src/index.ts",
    "src/index.tsx",
    "src/index.mts",
    "src/index.cts",
    "src/index.js",
    "src/index.mjs",
    "src/index.cjs",
    "index.ts",
    "index.tsx",
    "index.js",
    "index.mjs",
];

fn discover_workspace_packages(
    repo_path: &Path,
) -> HashMap<String, code_explorer_lang::import_resolvers::types::WorkspacePackage> {
    use code_explorer_lang::import_resolvers::types::WorkspacePackage;

    let globs = read_workspace_globs(repo_path);
    let mut found: HashMap<String, Vec<WorkspacePackage>> = HashMap::new();
    if let Some((name, package)) = read_workspace_package(repo_path, repo_path) {
        found.entry(name).or_default().push(package);
    }
    if !globs.is_empty() {
        walk_workspace_packages(repo_path, repo_path, 0, &globs, &mut found);
    }
    found
        .into_iter()
        .filter_map(|(name, packages)| {
            if packages.len() == 1 {
                Some((name, packages.into_iter().next().unwrap()))
            } else {
                None
            }
        })
        .collect()
}

fn walk_workspace_packages(
    repo: &Path,
    dir: &Path,
    depth: usize,
    globs: &[String],
    found: &mut HashMap<String, Vec<code_explorer_lang::import_resolvers::types::WorkspacePackage>>,
) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() || !kind.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if matches!(
            name.as_ref(),
            "node_modules" | ".git" | "target" | "dist" | ".codeexplorer"
        ) {
            continue;
        }
        let child = entry.path();
        let rel = child
            .strip_prefix(repo)
            .unwrap_or(&child)
            .to_string_lossy()
            .replace('\\', "/");
        if globs.iter().any(|glob| workspace_glob_match(glob, &rel)) {
            if let Some((pkg_name, package)) = read_workspace_package(repo, &child) {
                found.entry(pkg_name).or_default().push(package);
            }
        }
        walk_workspace_packages(repo, &child, depth + 1, globs, found);
    }
}

fn read_workspace_globs(repo: &Path) -> Vec<String> {
    let mut globs = Vec::new();
    if let Some(value) = parse_json_like_file(&repo.join("package.json")) {
        if let Some(workspaces) = value.get("workspaces") {
            push_workspace_list(workspaces, &mut globs);
            if let Some(packages) = workspaces.get("packages") {
                push_workspace_list(packages, &mut globs);
            }
        }
    }
    if let Ok(text) = std::fs::read_to_string(repo.join("pnpm-workspace.yaml")) {
        globs.extend(pnpm_package_globs(&text));
    }
    globs
}

fn push_workspace_list(value: &Value, globs: &mut Vec<String>) {
    let Some(items) = value.as_array() else {
        return;
    };
    for item in items {
        if let Some(glob) = item.as_str() {
            let glob = glob.trim().trim_matches('/').to_string();
            if !glob.is_empty() && !globs.contains(&glob) {
                globs.push(glob);
            }
        }
    }
}

/// The `packages:` list of a pnpm-workspace.yaml. Only that list is read.
///
/// Both shapes are accepted, without a YAML crate:
/// a block (`packages:` then `- 'packages/*'`) and a one-line list
/// (`packages: ['packages/*']` or `packages: ["packages/*"]`).
/// A `#` outside quotes is a comment, so `packages: # monorepo` still opens
/// the block, and `# don't` is not read as a glob.
fn pnpm_package_globs(text: &str) -> Vec<String> {
    let mut globs = Vec::new();
    let mut in_packages = false;
    for line in text.lines() {
        let visible = strip_yaml_comment(line);
        let trimmed = visible.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let top_level = !line.starts_with(' ') && !line.starts_with('\t');
        if top_level {
            if let Some(rest) = packages_key_rest(trimmed) {
                let rest = rest.trim();
                if rest.is_empty() {
                    in_packages = true;
                } else {
                    // The value is complete on this line. Indented lines that
                    // follow belong to another key, not to this list.
                    in_packages = false;
                    push_quoted_pnpm_items(rest, &mut globs);
                }
            } else {
                in_packages = false;
            }
            continue;
        }
        if !in_packages {
            continue;
        }
        let item = trimmed.trim_start_matches('-').trim();
        let item = item.trim_matches(|c| c == '"' || c == '\'' || c == ',');
        if !item.is_empty() {
            globs.push(item.to_string());
        }
    }
    globs
}

/// YAML 1.2: `#` starts a comment only outside quotes, and only at the
/// start of the line or after whitespace. The returned slice has no comment.
fn strip_yaml_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut prev_ws = true;
    for (i, ch) in line.char_indices() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            prev_ws = false;
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            prev_ws = false;
            continue;
        }
        if ch == '#' && prev_ws {
            return line[..i].trim_end();
        }
        prev_ws = ch.is_whitespace();
    }
    line.trim_end()
}

/// `packages:` or `packages :` at the start of a trimmed line.
/// The remainder is the inline value, empty when the list is a block.
fn packages_key_rest(trimmed: &str) -> Option<&str> {
    let rest = trimmed.strip_prefix("packages")?;
    rest.trim_start().strip_prefix(':')
}

/// Quoted globs inside `['packages/*', "apps/*"]`. Unquoted tokens are left
/// out: pnpm quotes these globs, and reading the quotes needs no parser.
fn push_quoted_pnpm_items(text: &str, globs: &mut Vec<String>) {
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\'' && ch != '"' {
            continue;
        }
        let mut item = String::new();
        for next in chars.by_ref() {
            if next == ch {
                break;
            }
            item.push(next);
        }
        let item = item.trim().trim_matches('/');
        if !item.is_empty() && !globs.iter().any(|existing| existing == item) {
            globs.push(item.to_string());
        }
    }
}

fn workspace_glob_match(pattern: &str, path: &str) -> bool {
    fn rec(pattern: &[&str], value: &[&str]) -> bool {
        if pattern.is_empty() {
            return value.is_empty();
        }
        if pattern[0] == "**" {
            return rec(&pattern[1..], value) || (!value.is_empty() && rec(pattern, &value[1..]));
        }
        if value.is_empty() {
            return false;
        }
        segment_glob(pattern[0], value[0]) && rec(&pattern[1..], &value[1..])
    }
    let pattern: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    let value: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    rec(&pattern, &value)
}

fn segment_glob(pattern: &str, value: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == value;
    }
    let mut rest = value;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            if !rest.starts_with(part) {
                return false;
            }
            rest = &rest[part.len()..];
            continue;
        }
        if i == parts.len() - 1 {
            return rest.ends_with(part);
        }
        match rest.find(part) {
            Some(pos) => rest = &rest[pos + part.len()..],
            None => return false,
        }
    }
    true
}

fn read_workspace_package(
    repo: &Path,
    dir: &Path,
) -> Option<(
    String,
    code_explorer_lang::import_resolvers::types::WorkspacePackage,
)> {
    use code_explorer_lang::import_resolvers::types::WorkspacePackage;

    let value = parse_json_like_file(&dir.join("package.json"))?;
    let name = value.get("name").and_then(Value::as_str)?.trim();
    if name.is_empty() {
        return None;
    }
    let rel_dir = dir
        .strip_prefix(repo)
        .unwrap_or(dir)
        .to_string_lossy()
        .replace('\\', "/");
    let rel_dir = rel_dir.trim_matches('/').to_string();
    let mut entries: HashMap<String, Vec<String>> = HashMap::new();
    if let Some(exports) = value.get("exports") {
        if let Some(map) = exports.as_object() {
            if map.keys().any(|key| key.starts_with('.')) {
                for (key, target) in map {
                    if !key.starts_with('.') {
                        continue;
                    }
                    let sub = if key == "." {
                        String::new()
                    } else {
                        key.trim_start_matches("./").to_string()
                    };
                    let mut paths = Vec::new();
                    collect_export_paths(target, &mut paths);
                    entries.insert(sub, expand_export_paths(&rel_dir, &paths));
                }
            } else {
                let mut paths = Vec::new();
                collect_export_paths(exports, &mut paths);
                entries.insert(String::new(), expand_export_paths(&rel_dir, &paths));
            }
        } else {
            let mut paths = Vec::new();
            collect_export_paths(exports, &mut paths);
            entries.insert(String::new(), expand_export_paths(&rel_dir, &paths));
        }
    }
    if !entries.contains_key("") {
        let mut paths = Vec::new();
        for field in ["main", "module"] {
            if let Some(path) = value.get(field).and_then(Value::as_str) {
                paths.push(path.to_string());
            }
        }
        if !paths.is_empty() {
            entries.insert(String::new(), expand_export_paths(&rel_dir, &paths));
        }
    }
    let root = entries.entry(String::new()).or_default();
    for rel in WORKSPACE_CONVENTIONAL {
        push_unique(root, join_repo(&rel_dir, rel));
    }
    Some((
        name.to_string(),
        WorkspacePackage {
            dir: rel_dir,
            entries,
        },
    ))
}

fn collect_export_paths(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::String(path) if path.starts_with('.') => out.push(path.clone()),
        Value::Array(items) => {
            for item in items {
                collect_export_paths(item, out);
            }
        }
        Value::Object(map) => {
            for target in map.values() {
                collect_export_paths(target, out);
            }
        }
        _ => {}
    }
}

fn expand_export_paths(dir: &str, published: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for path in published {
        let rel = path.trim_start_matches("./");
        if let Some(rest) = rel.strip_prefix("dist/") {
            if let Some(stem) = strip_js_extension(rest) {
                for ext in WORKSPACE_SOURCE_EXTS {
                    push_unique(&mut out, join_repo(dir, &format!("src/{stem}{ext}")));
                }
            }
        }
        push_unique(&mut out, join_repo(dir, rel));
    }
    out
}

fn strip_js_extension(path: &str) -> Option<&str> {
    [".mjs", ".cjs", ".js", ".mts", ".cts", ".ts", ".tsx", ".jsx"]
        .iter()
        .find_map(|ext| path.strip_suffix(ext))
}

fn join_repo(dir: &str, rel: &str) -> String {
    if dir.is_empty() {
        rel.to_string()
    } else {
        format!("{dir}/{rel}")
    }
}

fn push_unique(out: &mut Vec<String>, item: String) {
    if !item.is_empty() && !out.contains(&item) {
        out.push(item);
    }
}

fn discover_ts_config_paths(repo_path: &Path) -> Vec<PathBuf> {
    let mut configs = Vec::new();
    let mut current = Some(repo_path);
    let mut depth = 0;

    while let Some(dir) = current {
        if depth > 3 {
            break;
        }

        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut dir_configs: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(is_ts_config_name)
                })
                .collect();
            dir_configs.sort();
            configs.extend(dir_configs);
        }

        current = dir.parent();
        depth += 1;
    }

    configs
}

fn is_ts_config_name(name: &str) -> bool {
    (name == "tsconfig.json"
        || name == "jsconfig.json"
        || (name.starts_with("tsconfig.") && name.ends_with(".json"))
        || (name.starts_with("jsconfig.") && name.ends_with(".json")))
        && !name.ends_with(".tmp.json")
}

fn parse_json_like_file(path: &Path) -> Option<Value> {
    let content = std::fs::read_to_string(path).ok()?;
    let stripped = strip_json_comments(&content);
    let stripped = strip_trailing_commas(&stripped);
    serde_json::from_str(&stripped).ok()
}

fn strip_json_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;

    while let Some(ch) = chars.next() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }

        if ch == '"' {
            in_string = true;
            out.push(ch);
            continue;
        }

        if ch == '/' {
            match chars.peek().copied() {
                Some('/') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if next == '\n' {
                            out.push('\n');
                            break;
                        }
                    }
                    continue;
                }
                Some('*') => {
                    chars.next();
                    let mut prev = '\0';
                    for next in chars.by_ref() {
                        if next == '\n' {
                            out.push('\n');
                        }
                        if prev == '*' && next == '/' {
                            break;
                        }
                        prev = next;
                    }
                    continue;
                }
                _ => {}
            }
        }

        out.push(ch);
    }

    out
}

fn strip_trailing_commas(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;

    while i < chars.len() {
        let ch = chars[i];
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        if ch == '"' {
            in_string = true;
            out.push(ch);
            i += 1;
            continue;
        }

        if ch == ',' {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && matches!(chars[j], '}' | ']') {
                i += 1;
                continue;
            }
        }

        out.push(ch);
        i += 1;
    }

    out
}

fn normalize_config_path(
    repo_path: &Path,
    config_dir: &Path,
    base_url: Option<&str>,
    target: &str,
) -> Option<String> {
    let target = target.trim();
    if target.is_empty() {
        return None;
    }

    let base = base_url.filter(|base| !base.is_empty()).unwrap_or(".");
    let abs = normalize_pathbuf(config_dir.join(base).join(target));
    let repo = normalize_pathbuf(repo_path);
    let rel = abs.strip_prefix(&repo).ok().unwrap_or(&abs);
    let normalized = rel.to_string_lossy().replace('\\', "/");
    Some(normalized.trim_start_matches("./").to_string())
}

fn normalize_pathbuf(path: impl AsRef<Path>) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.as_ref().components() {
        use std::path::Component;
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

/// Build a reverse import map (imported_file -> set of files that import it).
#[allow(dead_code)]
pub fn build_reverse_import_map(import_map: &ImportMap) -> HashMap<String, HashSet<String>> {
    let mut reverse: HashMap<String, HashSet<String>> = HashMap::new();
    for (file, imports) in import_map {
        for imported in imports {
            reverse
                .entry(imported.clone())
                .or_default()
                .insert(file.clone());
        }
    }
    reverse
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_export_aliases_detect_default_function() {
        assert_eq!(
            extract_local_export_aliases("export default function runTask() { return 1; }"),
            vec![("default".to_string(), "runTask".to_string())]
        );
    }

    #[test]
    fn local_export_aliases_detect_default_class() {
        assert_eq!(
            extract_local_export_aliases("export default abstract class Service {}"),
            vec![("default".to_string(), "Service".to_string())]
        );
    }

    #[test]
    fn local_export_aliases_detect_default_identifier() {
        assert_eq!(
            extract_local_export_aliases("export default runTask;"),
            vec![("default".to_string(), "runTask".to_string())]
        );
    }

    #[test]
    fn local_export_aliases_ignore_default_expression() {
        assert!(extract_local_export_aliases("export default memo(Component);").is_empty());
    }

    #[test]
    fn local_export_aliases_detect_default_object_members() {
        assert_eq!(
            extract_local_export_aliases(
                r#"export default {
  runTask,
  task: runTask,
  inline: () => 1,
  "quoted": runTask,
  config: { nested: true },
  ...extra
};"#
            ),
            vec![
                ("default.runTask".to_string(), "runTask".to_string()),
                ("default.task".to_string(), "runTask".to_string()),
                ("default.inline".to_string(), "inline".to_string()),
                ("default.quoted".to_string(), "runTask".to_string())
            ]
        );
    }

    #[test]
    fn local_export_aliases_detect_named_object_members() {
        assert_eq!(
            extract_local_export_aliases(
                r#"export const logger = {
  debug: (message: string) => getLogger().debug(message),
  warn,
  child(source: string) { return getLogger().child(source); },
  config: { nested: true },
};"#
            ),
            vec![
                ("logger.debug".to_string(), "debug".to_string()),
                ("logger.warn".to_string(), "warn".to_string()),
                ("logger.child".to_string(), "child".to_string())
            ]
        );
    }

    #[test]
    fn local_export_aliases_detect_annotated_named_object_members() {
        assert_eq!(
            extract_local_export_aliases(
                r#"export const logger: Record<string, (message: string) => void> = {
  debug: (message: string) => getLogger().debug(message),
  warn,
};"#
            ),
            vec![
                ("logger.debug".to_string(), "debug".to_string()),
                ("logger.warn".to_string(), "warn".to_string())
            ]
        );
    }

    #[test]
    fn workspace_package_names_come_from_package_json() {
        let dir = std::env::temp_dir().join(format!(
            "ce-ws-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let write = |rel: &str, body: &str| {
            let path = dir.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, body).unwrap();
        };
        write("pnpm-workspace.yaml", "packages:\n  - 'packages/*'\n");
        write("package.json", r#"{"name":"@acme/root"}"#);
        write(
            "packages/app/package.json",
            r#"{"name":"@acme/app","exports":"./dist/index.mjs"}"#,
        );
        write(
            "packages/tools/package.json",
            r#"{"name":"@acme/tools","exports":{".":"./dist/index.mjs","./changelog":"./dist/changelog.mjs"}}"#,
        );
        write(
            "packages/cli/package.json",
            r#"{"name":"@acme/cli","exports":"./dist/index.mjs"}"#,
        );
        write(
            "packages/decoy-cli/package.json",
            r#"{"name":"@acme/cli","exports":"./dist/index.mjs"}"#,
        );
        write(
            "node_modules/left-pad/package.json",
            r#"{"name":"left-pad"}"#,
        );
        write("skipped/pkg/package.json", r#"{"name":"@acme/skipped"}"#);

        let configs = build_import_configs(&dir);
        let app = configs
            .workspace_packages
            .get("@acme/app")
            .expect("app name");
        assert_eq!(app.dir, "packages/app");
        let root = app.entries.get("").expect("package root");
        assert_eq!(
            root.first().map(String::as_str),
            Some("packages/app/src/index.ts"),
            "source rewrite comes before the published dist path: {root:?}"
        );
        assert!(root.iter().any(|p| p.ends_with("dist/index.mjs")));
        let tools = configs
            .workspace_packages
            .get("@acme/tools")
            .expect("tools");
        assert_eq!(
            tools
                .entries
                .get("changelog")
                .and_then(|v| v.first())
                .map(String::as_str),
            Some("packages/tools/src/changelog.ts")
        );
        assert!(configs.workspace_packages.contains_key("@acme/root"));
        assert!(
            !configs.workspace_packages.contains_key("@acme/cli"),
            "a duplicated name is omitted"
        );
        assert!(!configs.workspace_packages.contains_key("left-pad"));
        assert!(!configs.workspace_packages.contains_key("@acme/skipped"));

        std::fs::remove_dir_all(&dir).ok();
    }

    /// `@w/lib` must become an IMPORTS edge for the block list and for the
    /// one-line list, with single or double quotes.
    #[test]
    fn scoped_import_is_an_imports_edge_for_block_and_inline_pnpm_workspace() {
        for yaml in [
            "packages:\n  - 'packages/*'\n",
            "packages: ['packages/*']\n",
            "packages: [\"packages/*\"]\n",
            "packages: # monorepo packages\n  - 'packages/*'\n",
        ] {
            let dir = std::env::temp_dir().join(format!(
                "ce-pnpm-inline-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let write = |rel: &str, body: &str| {
                let path = dir.join(rel);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, body).unwrap();
            };
            write("pnpm-workspace.yaml", yaml);
            write("packages/lib/package.json", r#"{"name":"@w/lib"}"#);
            write("packages/lib/src/index.ts", "export const value = 1;\n");
            write(
                "packages/app/src/main.ts",
                "import { value } from \"@w/lib\";\n",
            );

            let lib = "packages/lib/src/index.ts";
            let app = "packages/app/src/main.ts";
            let files = vec![
                FileEntry {
                    path: lib.to_string(),
                    content: "export const value = 1;\n".to_string(),
                    size: 24,
                    language: Some(SupportedLanguage::TypeScript),
                },
                FileEntry {
                    path: app.to_string(),
                    content: "import { value } from \"@w/lib\";\n".to_string(),
                    size: 34,
                    language: Some(SupportedLanguage::TypeScript),
                },
            ];
            let extracted = ExtractedData {
                imports: vec![crate::phases::parsing::ExtractedImport {
                    file_path: app.to_string(),
                    raw_import_path: "@w/lib".to_string(),
                    binding_text: Some("import { value } from \"@w/lib\";".to_string()),
                    language: "typescript".to_string(),
                    type_only: false,
                }],
                ..Default::default()
            };
            let mut graph = KnowledgeGraph::new();
            let symbols = SymbolTable::new();
            resolve_imports(&mut graph, &dir, &files, &extracted, &symbols)
                .unwrap_or_else(|err| panic!("resolve_imports failed for {yaml:?}: {err}"));

            let imports: Vec<_> = graph
                .iter_relationships()
                .filter(|rel| rel.rel_type == RelationshipType::Imports)
                .collect();
            assert_eq!(
                imports.len(),
                1,
                "yaml {yaml:?} must resolve @w/lib to one IMPORTS edge, got {imports:?}"
            );
            assert_eq!(imports[0].source_id, generate_id("File", app));
            assert_eq!(imports[0].target_id, generate_id("File", lib));
            assert_eq!(imports[0].confidence, 0.9);

            std::fs::remove_dir_all(&dir).ok();
        }
    }

    /// A `#` outside quotes is a YAML comment. `701b2614` read the block under
    /// `packages: # …`. The inline reader must not treat that comment as the
    /// whole list, nor an apostrophe in `# don't` as a quoted glob.
    #[test]
    fn pnpm_comment_keeps_the_block_list_and_ignores_a_trailing_note() {
        assert_eq!(
            pnpm_package_globs("packages: # monorepo packages\n  - 'packages/*'\n"),
            vec!["packages/*".to_string()],
            "a comment on the packages key must not hide the block list"
        );
        assert_eq!(
            pnpm_package_globs("packages: # 'not-a-glob'\n  - 'packages/*'\n"),
            vec!["packages/*".to_string()],
            "quotes inside the key comment are not globs"
        );
        assert_eq!(
            pnpm_package_globs("packages: ['packages/*'] # don't\n"),
            vec!["packages/*".to_string()],
            "an apostrophe in the trailing comment must not become a glob"
        );
        assert_eq!(
            pnpm_package_globs("packages: [\"packages/*\"] # don't\n"),
            vec!["packages/*".to_string()]
        );
        assert_eq!(
            pnpm_package_globs("packages:\n  - 'packages/*' # don't\n"),
            vec!["packages/*".to_string()],
            "a comment on a block item must not be part of the glob"
        );
        assert_eq!(
            pnpm_package_globs("packages: ['pkg#foo/*']\n"),
            vec!["pkg#foo/*".to_string()],
            "a hash inside quotes stays in the glob"
        );
    }

    #[test]
    fn local_export_aliases_detect_named_alias() {
        assert_eq!(
            extract_local_export_aliases("export { runTask as task, helper };"),
            vec![
                ("task".to_string(), "runTask".to_string()),
                ("helper".to_string(), "helper".to_string())
            ]
        );
    }
}
