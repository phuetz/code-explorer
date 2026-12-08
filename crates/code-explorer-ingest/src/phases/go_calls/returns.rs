//! Bounded local flow through concrete fields, parameters, locals, and method
//! returns. Interfaces alone never select an implementation, and unknown
//! values stop inference.
use super::{dir, text, ExtractedCall, FileEntry, GoFile};
use std::collections::{HashMap, HashSet};
use tree_sitter::{Node, Tree};

pub(super) type TypeRef = (String, String);

#[derive(Clone, Default, Debug)]
enum Value {
    Type(TypeRef),
    Field(Box<Value>, String),
    Call(Box<Value>, String),
    #[default]
    Unknown,
}

#[derive(Default)]
struct Fields {
    named: HashMap<String, TypeRef>,
    embedded: Vec<TypeRef>,
}

#[derive(Default)]
struct Returns {
    declared: Option<TypeRef>,
    values: Vec<Value>,
}

#[derive(Default)]
pub(super) struct GoReturns {
    packages: HashMap<String, String>,
    dir_to_package: HashMap<String, String>,
    types: HashMap<TypeRef, Fields>,
    interfaces: HashSet<TypeRef>,
    concrete_types: HashSet<TypeRef>,
    methods: HashMap<(String, String, String), Returns>,
    receivers: HashMap<(String, usize, String), Value>,
}

fn resolve_type_node(
    mut node: Node,
    src: &[u8],
    current_pkg: &str,
    file_imports: &HashMap<String, Option<String>>,
    dir_to_pkg: &HashMap<String, String>,
) -> Option<TypeRef> {
    loop {
        match node.kind() {
            "pointer_type" | "parenthesized_type" => {
                node = node.named_child(0)?;
            }
            "generic_type" => {
                node = node
                    .child_by_field_name("type")
                    .or_else(|| node.named_child(0))?;
            }
            _ => break,
        }
    }
    match node.kind() {
        "type_identifier" => Some((current_pkg.to_string(), text(node, src).to_string())),
        "qualified_type" => {
            let pkg_alias = text(node.child_by_field_name("package")?, src);
            let type_name = text(node.child_by_field_name("name")?, src);
            match file_imports.get(pkg_alias)? {
                Some(target_dir) => {
                    let target_pkg = dir_to_pkg
                        .get(target_dir)
                        .cloned()
                        .unwrap_or_else(|| format!("{target_dir}#{pkg_alias}"));
                    Some((target_pkg, type_name.to_string()))
                }
                None => Some((format!("@ext:{pkg_alias}"), type_name.to_string())),
            }
        }
        _ => None,
    }
}

fn parse_struct_fields(
    struct_node: Node,
    src: &[u8],
    current_pkg: &str,
    file_imports: &HashMap<String, Option<String>>,
    dir_to_pkg: &HashMap<String, String>,
) -> Fields {
    let mut fields = Fields::default();
    if let Some(body) = struct_node.named_child(0) {
        let mut cursor = body.walk();
        for field in body.named_children(&mut cursor) {
            if field.kind() != "field_declaration" {
                continue;
            }
            let Some(ty) = field
                .child_by_field_name("type")
                .and_then(|n| resolve_type_node(n, src, current_pkg, file_imports, dir_to_pkg))
            else {
                continue;
            };
            let mut c = field.walk();
            let names: Vec<_> = field.children_by_field_name("name", &mut c).collect();
            if names.is_empty() {
                fields.embedded.push(ty);
            } else {
                for name in names {
                    fields.named.insert(text(name, src).into(), ty.clone());
                }
            }
        }
    }
    fields
}

fn value(
    node: Node,
    src: &[u8],
    env: &HashMap<String, Value>,
    current_pkg: &str,
    file_path: &str,
    file_imports: &HashMap<String, Option<String>>,
    dir_to_pkg: &HashMap<String, String>,
) -> Value {
    match node.kind() {
        "identifier" => env.get(text(node, src)).cloned().unwrap_or_default(),
        "parenthesized_expression" => node
            .named_child(0)
            .map(|n| {
                value(
                    n,
                    src,
                    env,
                    current_pkg,
                    file_path,
                    file_imports,
                    dir_to_pkg,
                )
            })
            .unwrap_or_default(),
        "unary_expression" => {
            let op = node
                .child_by_field_name("operator")
                .map(|n| text(n, src))
                .unwrap_or_else(|| {
                    let full = text(node, src).trim_start();
                    if full.starts_with('&') {
                        "&"
                    } else if full.starts_with('*') {
                        "*"
                    } else {
                        ""
                    }
                });
            if matches!(op, "&" | "*") {
                node.child_by_field_name("operand")
                    .or_else(|| node.named_child(0))
                    .map(|n| {
                        value(
                            n,
                            src,
                            env,
                            current_pkg,
                            file_path,
                            file_imports,
                            dir_to_pkg,
                        )
                    })
                    .unwrap_or_default()
            } else {
                Value::Unknown
            }
        }
        "composite_literal" => {
            let Some(ty_node) = node.child_by_field_name("type") else {
                return Value::Unknown;
            };
            if ty_node.kind() == "struct_type" {
                Value::Type((
                    current_pkg.to_string(),
                    format!("@anon:{file_path}:{}", ty_node.start_byte()),
                ))
            } else {
                resolve_type_node(ty_node, src, current_pkg, file_imports, dir_to_pkg)
                    .map(Value::Type)
                    .unwrap_or_default()
            }
        }
        "selector_expression" => {
            match (
                node.child_by_field_name("operand"),
                node.child_by_field_name("field"),
            ) {
                (Some(owner), Some(field)) => Value::Field(
                    Box::new(value(
                        owner,
                        src,
                        env,
                        current_pkg,
                        file_path,
                        file_imports,
                        dir_to_pkg,
                    )),
                    text(field, src).into(),
                ),
                _ => Value::Unknown,
            }
        }
        "call_expression" => {
            let Some(func_node) = node.child_by_field_name("function") else {
                return Value::Unknown;
            };
            if func_node.kind() == "identifier"
                && text(func_node, src) == "new"
                && !env.contains_key("new")
            {
                if let Some(arg) = node
                    .child_by_field_name("arguments")
                    .and_then(|args| args.named_child(0))
                {
                    if let Some(ty_ref) =
                        resolve_type_node(arg, src, current_pkg, file_imports, dir_to_pkg)
                    {
                        return Value::Type(ty_ref);
                    }
                }
            }
            match value(
                func_node,
                src,
                env,
                current_pkg,
                file_path,
                file_imports,
                dir_to_pkg,
            ) {
                Value::Field(owner, name) => Value::Call(owner, name),
                _ => Value::Unknown,
            }
        }
        _ => Value::Unknown,
    }
}

fn collect_assigned_names(node: Node, src: &[u8], out: &mut HashSet<String>) {
    let mut pending = vec![node];
    while let Some(inner) = pending.pop() {
        if inner.kind() == "function_declaration" {
            continue;
        }
        if matches!(
            inner.kind(),
            "assignment_statement" | "short_var_declaration"
        ) {
            if let Some(left) = inner.child_by_field_name("left") {
                let mut c = left.walk();
                for name in left.named_children(&mut c) {
                    if name.kind() == "identifier" {
                        out.insert(text(name, src).to_string());
                    }
                }
            }
        } else if inner.kind() == "var_spec" {
            let mut c = inner.walk();
            for name in inner.children_by_field_name("name", &mut c) {
                out.insert(text(name, src).to_string());
            }
        } else if matches!(inner.kind(), "inc_statement" | "dec_statement") {
            if let Some(target) = inner.named_child(0) {
                if target.kind() == "identifier" {
                    out.insert(text(target, src).to_string());
                }
            }
        } else if inner.kind() == "unary_expression"
            && text(inner, src).trim_start().starts_with('&')
        {
            if let Some(op) = inner
                .child_by_field_name("operand")
                .or_else(|| inner.named_child(0))
            {
                if op.kind() == "identifier" {
                    out.insert(text(op, src).to_string());
                }
            }
        }
        let mut c = inner.walk();
        pending.extend(inner.named_children(&mut c));
    }
}

fn collect_closure_assigned_names(node: Node, src: &[u8], out: &mut HashSet<String>) {
    let mut pending = vec![node];
    while let Some(inner) = pending.pop() {
        if inner.kind() == "function_declaration" {
            continue;
        }
        if inner.kind() == "func_literal" {
            if let Some(body) = inner.child_by_field_name("body") {
                collect_assigned_names(body, src, out);
            }
            continue;
        }
        let mut c = inner.walk();
        pending.extend(inner.named_children(&mut c));
    }
}

impl GoReturns {
    pub fn build(trees: &[(&FileEntry, Tree)], files: &HashMap<String, GoFile>) -> Self {
        let mut index = Self::default();
        let mut parsed = Vec::new();
        for (file, tree) in trees {
            let package_name = &files[&file.path].package;
            if package_name.is_empty() {
                continue;
            }
            let pkg_dir = dir(&file.path).to_string();
            let package = format!("{pkg_dir}#{package_name}");
            index.packages.insert(file.path.clone(), package.clone());
            if !file.path.ends_with("_test.go") {
                index.dir_to_package.insert(pkg_dir, package.clone());
            } else {
                index
                    .dir_to_package
                    .entry(pkg_dir)
                    .or_insert_with(|| package.clone());
            }
            parsed.push((file, tree, package));
        }

        // Pass 1: collect all types (structs, interfaces, named concrete types, anonymous structs)
        // and method receiver types across the repository.
        for (file, tree, package) in &parsed {
            let src = file.content.as_bytes();
            let file_imports = &files[&file.path].imports;
            let mut stack = vec![tree.root_node()];
            while let Some(node) = stack.pop() {
                match node.kind() {
                    "type_spec" => {
                        if let (Some(name), Some(ty)) = (
                            node.child_by_field_name("name"),
                            node.child_by_field_name("type"),
                        ) {
                            let key = (package.clone(), text(name, src).to_string());
                            if ty.kind() == "interface_type" {
                                index.interfaces.insert(key);
                            } else {
                                index.concrete_types.insert(key.clone());
                                if ty.kind() == "struct_type" {
                                    let fields = parse_struct_fields(
                                        ty,
                                        src,
                                        package,
                                        file_imports,
                                        &index.dir_to_package,
                                    );
                                    index.types.insert(key, fields);
                                }
                            }
                        }
                    }
                    "composite_literal" | "var_spec" => {
                        if let Some(ty_node) = node.child_by_field_name("type") {
                            if ty_node.kind() == "struct_type" {
                                let key = (
                                    package.clone(),
                                    format!("@anon:{}:{}", file.path, ty_node.start_byte()),
                                );
                                let fields = parse_struct_fields(
                                    ty_node,
                                    src,
                                    package,
                                    file_imports,
                                    &index.dir_to_package,
                                );
                                index.concrete_types.insert(key.clone());
                                index.types.insert(key, fields);
                            }
                        }
                    }
                    "method_declaration" => {
                        if let Some(recv) = node
                            .child_by_field_name("receiver")
                            .and_then(|n| n.named_child(0))
                        {
                            if let Some(ty_ref) = recv.child_by_field_name("type").and_then(|n| {
                                resolve_type_node(
                                    n,
                                    src,
                                    package,
                                    file_imports,
                                    &index.dir_to_package,
                                )
                            }) {
                                index.concrete_types.insert(ty_ref);
                            }
                        }
                    }
                    _ => {}
                }
                let mut cursor = node.walk();
                stack.extend(node.named_children(&mut cursor));
            }
        }

        // Pass 2: walk method and function bodies with full knowledge of concrete types.
        for (file, tree, package) in &parsed {
            let file_imports = &files[&file.path].imports;
            let mut stack = vec![tree.root_node()];
            while let Some(node) = stack.pop() {
                if node.kind() == "method_declaration" {
                    index.method(node, file, package, file_imports);
                } else if node.kind() == "function_declaration" {
                    index.function(node, file, package, file_imports);
                }
                let mut cursor = node.walk();
                stack.extend(node.named_children(&mut cursor));
            }
        }

        index
    }

    fn is_concrete_type(&self, ty_ref: &TypeRef) -> bool {
        !self.interfaces.contains(ty_ref)
            && (self.types.contains_key(ty_ref) || self.concrete_types.contains(ty_ref))
    }

    fn bind_parameters(
        &self,
        params_node: Option<Node>,
        src: &[u8],
        current_pkg: &str,
        file_imports: &HashMap<String, Option<String>>,
        env: &mut HashMap<String, Value>,
    ) {
        let Some(params) = params_node else {
            return;
        };
        let mut cursor = params.walk();
        for param in params.named_children(&mut cursor) {
            if param.kind() != "parameter_declaration" {
                continue;
            }
            let ty_ref = param.child_by_field_name("type").and_then(|t| {
                resolve_type_node(t, src, current_pkg, file_imports, &self.dir_to_package)
            });
            let concrete_ty = ty_ref.filter(|tr| self.is_concrete_type(tr));
            let mut c = param.walk();
            for name_node in param.children_by_field_name("name", &mut c) {
                let name = text(name_node, src);
                if let Some(tr) = &concrete_ty {
                    env.insert(name.to_string(), Value::Type(tr.clone()));
                } else {
                    env.remove(name);
                }
            }
        }
    }

    fn function(
        &mut self,
        node: Node,
        file: &FileEntry,
        package: &str,
        file_imports: &HashMap<String, Option<String>>,
    ) {
        let src = file.content.as_bytes();
        let Some(body) = node.child_by_field_name("body") else {
            return;
        };
        let mut env = HashMap::new();
        self.bind_parameters(
            node.child_by_field_name("parameters"),
            src,
            package,
            file_imports,
            &mut env,
        );
        let mut complex_return = false;
        let mut returns = Returns::default();
        self.walk_block(
            body,
            file,
            package,
            file_imports,
            &mut env,
            true,
            &mut complex_return,
            &mut returns,
        );
    }

    fn method(
        &mut self,
        node: Node,
        file: &FileEntry,
        package: &str,
        file_imports: &HashMap<String, Option<String>>,
    ) {
        let src = file.content.as_bytes();
        let Some(receiver) = node
            .child_by_field_name("receiver")
            .and_then(|n| n.named_child(0))
        else {
            return;
        };
        let (Some(ty_ref), Some(method), Some(body)) = (
            receiver.child_by_field_name("type").and_then(|n| {
                resolve_type_node(n, src, package, file_imports, &self.dir_to_package)
            }),
            node.child_by_field_name("name"),
            node.child_by_field_name("body"),
        ) else {
            return;
        };
        let declared = node.child_by_field_name("result").and_then(|n| {
            if n.kind() == "parameter_list" {
                n.named_child(0)?.child_by_field_name("type").and_then(|t| {
                    resolve_type_node(t, src, package, file_imports, &self.dir_to_package)
                })
            } else {
                resolve_type_node(n, src, package, file_imports, &self.dir_to_package)
            }
        });
        let mut returns = Returns {
            declared,
            values: Vec::new(),
        };
        let mut env = HashMap::new();
        self.bind_parameters(
            node.child_by_field_name("parameters"),
            src,
            package,
            file_imports,
            &mut env,
        );
        if let Some(name) = receiver.child_by_field_name("name") {
            env.insert(text(name, src).to_string(), Value::Type(ty_ref.clone()));
        }
        let mut complex_return = false;
        self.walk_block(
            body,
            file,
            package,
            file_imports,
            &mut env,
            true,
            &mut complex_return,
            &mut returns,
        );
        if complex_return {
            returns.values.clear();
        }
        let key = (package.into(), ty_ref.1, text(method, src).into());
        // Duplicate declarations (e.g. build variants) are not disambiguated here.
        self.methods
            .entry(key)
            .and_modify(|r| *r = Returns::default())
            .or_insert(returns);
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_block(
        &mut self,
        block: Node,
        file: &FileEntry,
        package: &str,
        file_imports: &HashMap<String, Option<String>>,
        env: &mut HashMap<String, Value>,
        is_top_block: bool,
        complex_return: &mut bool,
        returns: &mut Returns,
    ) {
        let src = file.content.as_bytes();
        let file_path = file.path.as_str();
        let mut cursor = block.walk();
        // Go's block contains a statement_list in recent tree-sitter grammars.
        let statements = block
            .named_children(&mut cursor)
            .find(|n| n.kind() == "statement_list")
            .unwrap_or(block);
        let mut closure_assigned = HashSet::new();
        collect_closure_assigned_names(statements, src, &mut closure_assigned);
        let mut cursor = statements.walk();
        let stmt_list: Vec<_> = statements.named_children(&mut cursor).collect();
        for (stmt_idx, statement) in stmt_list.iter().copied().enumerate() {
            let mut stack = vec![statement];
            while let Some(n) = stack.pop() {
                if n != statement && n.kind() == "function_declaration" {
                    continue;
                }
                if n != statement && n.kind() == "func_literal" {
                    if let Some(closure_body) = n.child_by_field_name("body") {
                        let mut closure_env = env.clone();
                        for mutated in &closure_assigned {
                            closure_env.remove(mutated);
                        }
                        let mut later_assigned = HashSet::new();
                        for later_stmt in &stmt_list[stmt_idx + 1..] {
                            collect_assigned_names(*later_stmt, src, &mut later_assigned);
                        }
                        for mutated in &later_assigned {
                            closure_env.remove(mutated);
                        }
                        self.bind_parameters(
                            n.child_by_field_name("parameters"),
                            src,
                            package,
                            file_imports,
                            &mut closure_env,
                        );
                        let mut closure_complex = false;
                        let mut closure_returns = Returns::default();
                        self.walk_block(
                            closure_body,
                            file,
                            package,
                            file_imports,
                            &mut closure_env,
                            false,
                            &mut closure_complex,
                            &mut closure_returns,
                        );
                        let mut assigned = HashSet::new();
                        collect_assigned_names(closure_body, src, &mut assigned);
                        for name in assigned {
                            env.remove(&name);
                        }
                    }
                    continue;
                }
                if n != statement
                    && matches!(
                        n.kind(),
                        "block"
                            | "expression_case"
                            | "default_case"
                            | "type_case"
                            | "communication_case"
                    )
                {
                    let mut branch_env = env.clone();
                    self.walk_block(
                        n,
                        file,
                        package,
                        file_imports,
                        &mut branch_env,
                        false,
                        complex_return,
                        returns,
                    );
                    let mut assigned = HashSet::new();
                    collect_assigned_names(n, src, &mut assigned);
                    for name in assigned {
                        env.remove(&name);
                    }
                    continue;
                }
                if n.kind() == "return_statement" && (!is_top_block || n != statement) {
                    *complex_return = true;
                }
                if n.kind() == "call_expression" {
                    if let Some(function) = n.child_by_field_name("function") {
                        if let Some(operand) = function.child_by_field_name("operand") {
                            let dir_to_pkg = &self.dir_to_package;
                            self.receivers.insert(
                                (file.path.clone(), n.start_byte(), text(operand, src).into()),
                                value(
                                    operand,
                                    src,
                                    env,
                                    package,
                                    file_path,
                                    file_imports,
                                    dir_to_pkg,
                                ),
                            );
                        }
                    }
                    for name in &closure_assigned {
                        env.remove(name);
                    }
                }
                let mut c = n.walk();
                let children: Vec<_> = n.named_children(&mut c).collect();
                for child in children.into_iter().rev() {
                    stack.push(child);
                }
            }
            if statement.kind() == "return_statement" {
                if is_top_block {
                    let dir_to_pkg = &self.dir_to_package;
                    returns.values.push(
                        statement
                            .named_child(0)
                            .and_then(|n| n.named_child(0))
                            .map(|n| {
                                value(n, src, env, package, file_path, file_imports, dir_to_pkg)
                            })
                            .unwrap_or_default(),
                    );
                } else {
                    *complex_return = true;
                }
            }
            if matches!(
                statement.kind(),
                "short_var_declaration" | "assignment_statement"
            ) {
                if let Some(left) = statement.child_by_field_name("left") {
                    let dir_to_pkg = &self.dir_to_package;
                    let rhs = statement
                        .child_by_field_name("right")
                        .and_then(|n| n.named_child(0))
                        .map(|n| value(n, src, env, package, file_path, file_imports, dir_to_pkg))
                        .unwrap_or_default();
                    let mut c = left.walk();
                    for (i, name) in left.named_children(&mut c).enumerate() {
                        if name.kind() == "identifier" {
                            env.insert(
                                text(name, src).into(),
                                if i == 0 { rhs.clone() } else { Value::Unknown },
                            );
                        }
                    }
                }
            } else if statement.kind() == "var_declaration" {
                let mut pending = vec![statement];
                while let Some(n) = pending.pop() {
                    if n.kind() == "var_spec" {
                        let has_value = n.child_by_field_name("value").is_some();
                        let spec_ty = n.child_by_field_name("type").and_then(|ty_node| {
                            if ty_node.kind() == "struct_type" {
                                Some((
                                    package.to_string(),
                                    format!("@anon:{file_path}:{}", ty_node.start_byte()),
                                ))
                            } else {
                                resolve_type_node(
                                    ty_node,
                                    src,
                                    package,
                                    file_imports,
                                    &self.dir_to_package,
                                )
                            }
                        });
                        let concrete_ty =
                            spec_ty.filter(|tr| !has_value && self.is_concrete_type(tr));
                        let mut c = n.walk();
                        for name in n.children_by_field_name("name", &mut c) {
                            let var_name = text(name, src);
                            if let Some(tr) = &concrete_ty {
                                env.insert(var_name.to_string(), Value::Type(tr.clone()));
                            } else {
                                env.remove(var_name);
                            }
                        }
                    }
                    let mut c = n.walk();
                    pending.extend(n.named_children(&mut c));
                }
            }
        }
    }

    fn field_type(&self, ty_ref: &TypeRef, name: &str, depth: usize) -> Option<TypeRef> {
        if depth > 24 {
            return None;
        }
        let fields = self.types.get(ty_ref)?;
        if let Some(ty) = fields.named.get(name) {
            return Some(ty.clone());
        }
        let mut candidates = fields
            .embedded
            .iter()
            .filter_map(|embedded| self.field_type(embedded, name, depth + 1));
        let candidate = candidates.next()?;
        candidates.next().is_none().then_some(candidate)
    }

    fn infer(&self, v: &Value, depth: usize) -> Option<TypeRef> {
        if depth > 24 {
            return None;
        }
        match v {
            Value::Type(ty_ref) => Some(ty_ref.clone()),
            Value::Field(owner, name) => {
                let owner_ty = self.infer(owner, depth + 1)?;
                self.field_type(&owner_ty, name, depth + 1)
            }
            Value::Call(owner, name) => {
                let (owner_pkg, owner_ty) = self.infer(owner, depth + 1)?;
                let returns = self.methods.get(&(owner_pkg, owner_ty, name.clone()))?;
                if let Some(declared) = returns
                    .declared
                    .as_ref()
                    .filter(|tr| self.types.contains_key(*tr))
                {
                    return Some(declared.clone());
                }
                let mut values = returns.values.iter();
                let ty = self.infer(values.next()?, depth + 1)?;
                values
                    .all(|v| self.infer(v, depth + 1).as_ref() == Some(&ty))
                    .then_some(ty)
            }
            Value::Unknown => None,
        }
    }

    pub fn receiver_type(&self, call: &ExtractedCall) -> Option<TypeRef> {
        self.infer(
            self.receivers.get(&(
                call.file_path.clone(),
                call.start_byte?,
                call.receiver_name.clone()?,
            ))?,
            0,
        )
    }

    pub fn package_of(&self, file: &str) -> Option<&str> {
        self.packages.get(file).map(String::as_str)
    }

    /// The declaring package and type for a uniquely promoted method.
    pub fn method_owner(&self, receiver: &TypeRef, method: &str) -> Option<TypeRef> {
        match self.method_owner_at(receiver, method, 0, &mut HashSet::new()) {
            MethodOwner::Exact(owner) => Some(owner),
            _ => None,
        }
    }

    fn method_owner_at(
        &self,
        receiver: &TypeRef,
        method: &str,
        depth: usize,
        seen: &mut HashSet<TypeRef>,
    ) -> MethodOwner {
        let (package, ty) = receiver;
        if self
            .methods
            .contains_key(&(package.clone(), ty.clone(), method.to_string()))
        {
            return MethodOwner::Exact(receiver.clone());
        }
        let Some(fields) = self.types.get(receiver) else {
            return MethodOwner::Absent;
        };
        if depth > 24 || !seen.insert(receiver.clone()) {
            return MethodOwner::Ambiguous;
        }
        let mut found = MethodOwner::Absent;
        for embedded in &fields.embedded {
            match self.method_owner_at(embedded, method, depth + 1, seen) {
                MethodOwner::Absent => continue,
                owner @ MethodOwner::Exact(_) if matches!(found, MethodOwner::Absent) => {
                    found = owner
                }
                _ => {
                    found = MethodOwner::Ambiguous;
                    break;
                }
            }
        }
        seen.remove(receiver);
        found
    }
}

enum MethodOwner {
    Exact(TypeRef),
    Absent,
    Ambiguous,
}
