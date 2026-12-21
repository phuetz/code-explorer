//! Cypher-subset parser and executor for the in-memory backend.
//!
//! Supports a limited but useful subset of Cypher:
//! - `MATCH (n:Label) RETURN n`
//! - `MATCH (n:Label) WHERE n.name = 'value' RETURN n`
//! - `MATCH (n:Label) WHERE n.name CONTAINS 'text' RETURN n`
//! - Boolean groups in `WHERE`, with `NOT` before `AND` before `OR`
//! - `MATCH (n)-[:TYPE]->(m) WHERE n.name = 'foo' RETURN m`
//! - Projected returns: `RETURN n.name, n.filePath`
//! - Aggregation: `RETURN count(n)`
//! - `ORDER BY n.field` / `ORDER BY n.field DESC`
//! - `LIMIT N`
//! - `CALL QUERY_FTS_INDEX('fts_Label', 'query'[, limit])` for full-text search

use std::collections::HashMap;

use code_explorer_core::graph::types::{GraphNode, GraphRelationship, NodeLabel, RelationshipType};
use code_explorer_core::graph::KnowledgeGraph;
use serde_json::Value;

use crate::error::DbError;

// ─── AST Types ──────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub enum CypherStatement {
    Match(MatchQuery),
    Call(CallQuery),
}

#[derive(Debug, Clone)]
pub struct MatchQuery {
    pub patterns: Vec<Pattern>,
    pub where_clause: Option<WhereExpr>,
    pub return_clause: ReturnClause,
    pub order_by: Option<(String, String, bool)>, // (var, field, ascending)
    pub limit: Option<usize>,
}

#[derive(Debug, Clone)]
pub enum Pattern {
    Node {
        var: String,
        label: Option<String>,
    },
    Relationship {
        src_var: String,
        src_label: Option<String>,
        rel_var: Option<String>,
        rel_type: Option<String>,
        dst_var: String,
        dst_label: Option<String>,
        direction: Direction,
        hops: Option<(usize, usize)>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Outgoing,
    Incoming,
    Both,
}

#[derive(Debug, Clone)]
pub enum WhereExpr {
    Eq(String, String, CypherValue),    // var.field = value
    NotEq(String, String, CypherValue), // var.field <> value  OR  var.field != value
    Compare(String, String, Comparison, CypherValue),
    Contains(String, String, String),   // var.field CONTAINS text
    StartsWith(String, String, String), // var.field STARTS WITH text
    EndsWith(String, String, String),   // var.field ENDS WITH text
    And(Box<WhereExpr>, Box<WhereExpr>),
    Or(Box<WhereExpr>, Box<WhereExpr>),
    Not(Box<WhereExpr>), // NOT expr
}

#[derive(Debug, Clone, Copy)]
pub enum Comparison {
    Lt,
    Gt,
    Le,
    Ge,
}

#[derive(Debug, Clone)]
pub enum CypherValue {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

#[derive(Debug, Clone)]
pub struct ReturnClause {
    pub items: Vec<ReturnItem>,
    pub distinct: bool,
}

#[derive(Debug, Clone)]
pub enum ReturnItem {
    Var(String),           // n → full node as JSON
    Field(String, String), // n.name → specific property
    Count(String),         // count(n)
}

#[derive(Debug, Clone)]
pub struct CallQuery {
    pub function_name: String,
    pub args: Vec<String>,
}

// ─── Tokens ─────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Ident(String),
    Str(String),
    Int(i64),
    Float(f64),
    LParen,
    RParen,
    LBracket,
    RBracket,
    Colon,
    Dot,
    Comma,
    Eq,
    Arrow,  // ->
    Dash,   // -
    LAngle, // < (also the incoming relationship arrow)
    RAngle, // >
    Le,     // <=
    Ge,     // >=
    NotEq,  // <> or !=
    Star,
    Eof,
}

fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut i = 0;

    while i < len {
        let c = chars[i];

        // Skip whitespace
        if c.is_whitespace() {
            i += 1;
            continue;
        }

        match c {
            '(' => {
                tokens.push(Token::LParen);
                i += 1;
            }
            ')' => {
                tokens.push(Token::RParen);
                i += 1;
            }
            '[' => {
                tokens.push(Token::LBracket);
                i += 1;
            }
            ']' => {
                tokens.push(Token::RBracket);
                i += 1;
            }
            ':' => {
                tokens.push(Token::Colon);
                i += 1;
            }
            '.' => {
                tokens.push(Token::Dot);
                i += 1;
            }
            ',' => {
                tokens.push(Token::Comma);
                i += 1;
            }
            '=' => {
                tokens.push(Token::Eq);
                i += 1;
            }
            '*' => {
                tokens.push(Token::Star);
                i += 1;
            }
            '<' => {
                if i + 1 < len && chars[i + 1] == '>' {
                    tokens.push(Token::NotEq);
                    i += 2;
                } else if i + 1 < len && chars[i + 1] == '=' {
                    tokens.push(Token::Le);
                    i += 2;
                } else {
                    tokens.push(Token::LAngle);
                    i += 1;
                }
            }
            '>' => {
                if i + 1 < len && chars[i + 1] == '=' {
                    tokens.push(Token::Ge);
                    i += 2;
                } else {
                    tokens.push(Token::RAngle);
                    i += 1;
                }
            }
            '!' => {
                if i + 1 < len && chars[i + 1] == '=' {
                    tokens.push(Token::NotEq);
                    i += 2;
                } else {
                    i += 1; // skip lone '!'
                }
            }
            '-' => {
                if i + 1 < len && chars[i + 1] == '>' {
                    tokens.push(Token::Arrow);
                    i += 2;
                } else if i + 1 < len && chars[i + 1].is_ascii_digit() {
                    tokens.push(read_number(&chars, &mut i)?);
                } else {
                    tokens.push(Token::Dash);
                    i += 1;
                }
            }
            '\'' => {
                // String literal — process escape sequences
                i += 1;
                let mut s = String::new();
                while i < len && chars[i] != '\'' {
                    if chars[i] == '\\' && i + 1 < len {
                        // Skip backslash, take the next character literally
                        i += 1;
                        s.push(chars[i]);
                        i += 1;
                    } else {
                        s.push(chars[i]);
                        i += 1;
                    }
                }
                tokens.push(Token::Str(s));
                if i < len {
                    i += 1; // skip closing quote
                }
            }
            _ if c.is_ascii_digit() => {
                tokens.push(read_number(&chars, &mut i)?);
            }
            _ if c.is_alphanumeric() || c == '_' => {
                let start = i;
                while i < len && (chars[i].is_alphanumeric() || chars[i] == '_') {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                tokens.push(Token::Ident(word));
            }
            _ => return Err(format!("Unexpected character '{}' at position {}", c, i)),
        }
    }

    tokens.push(Token::Eof);
    Ok(tokens)
}

fn read_number(chars: &[char], i: &mut usize) -> Result<Token, String> {
    let start = *i;
    if chars[*i] == '-' {
        *i += 1;
    }
    let mut dot_seen = false;
    while *i < chars.len()
        && (chars[*i].is_ascii_digit()
            || (chars[*i] == '.' && !dot_seen && chars.get(*i + 1) != Some(&'.')))
    {
        if chars[*i] == '.' {
            dot_seen = true;
        }
        *i += 1;
    }
    let literal: String = chars[start..*i].iter().collect();
    let error = || format!("Invalid numeric literal '{literal}' at position {start}");
    if dot_seen {
        literal
            .parse::<f64>()
            .map(Token::Float)
            .map_err(|_| error())
    } else {
        literal.parse::<i64>().map(Token::Int).map_err(|_| error())
    }
}

// ─── Parser ─────────────────────────────────────────────────────────────

// Every nested group recurses through the expression parser.
const MAX_WHERE_GROUP_DEPTH: usize = 64;

/// Parse a Cypher-like query string into a `CypherStatement`.
pub fn parse(input: &str) -> Result<CypherStatement, DbError> {
    let tokens = tokenize(input).map_err(parse_err)?;
    let mut parser = CypherParser { tokens, pos: 0 };
    let statement = parser.parse()?;
    parser.expect_token(&Token::Eof)?;
    Ok(statement)
}

/// Recursive-descent parser for the Cypher subset.
struct CypherParser {
    tokens: Vec<Token>,
    pos: usize,
}

type ParsedRelationship = (
    Direction,
    Option<String>,
    Option<String>,
    Option<(usize, usize)>,
);

impl CypherParser {
    fn peek(&self) -> &Token {
        self.tokens.get(self.pos).unwrap_or(&Token::Eof)
    }

    fn advance(&mut self) -> Token {
        let tok = self.tokens.get(self.pos).cloned().unwrap_or(Token::Eof);
        self.pos += 1;
        tok
    }

    fn expect_ident(&mut self) -> Result<String, DbError> {
        match self.advance() {
            Token::Ident(s) => Ok(s),
            other => Err(parse_err(format!("Expected identifier, got {:?}", other))),
        }
    }

    fn expect_token(&mut self, expected: &Token) -> Result<(), DbError> {
        let tok = self.advance();
        if &tok == expected {
            Ok(())
        } else {
            Err(parse_err(format!("Expected {:?}, got {:?}", expected, tok)))
        }
    }

    fn check_ident(&self, name: &str) -> bool {
        matches!(self.peek(), Token::Ident(s) if s.eq_ignore_ascii_case(name))
    }

    fn parse(&mut self) -> Result<CypherStatement, DbError> {
        if self.check_ident("MATCH") {
            self.parse_match().map(CypherStatement::Match)
        } else if self.check_ident("CALL") {
            self.parse_call().map(CypherStatement::Call)
        } else {
            Err(parse_err(format!(
                "Expected MATCH or CALL, got {:?}",
                self.peek()
            )))
        }
    }

    fn parse_call(&mut self) -> Result<CallQuery, DbError> {
        self.advance(); // CALL
        let func_name = self.expect_ident()?;
        self.expect_token(&Token::LParen)?;

        let mut args = Vec::new();
        loop {
            match self.peek().clone() {
                Token::RParen => {
                    self.advance();
                    break;
                }
                Token::Str(s) => {
                    args.push(s);
                    self.advance();
                    if matches!(self.peek(), Token::Comma) {
                        self.advance();
                    }
                }
                Token::Ident(s) => {
                    args.push(s);
                    self.advance();
                    if matches!(self.peek(), Token::Comma) {
                        self.advance();
                    }
                }
                Token::Int(n)
                    if func_name.eq_ignore_ascii_case("QUERY_FTS_INDEX") && args.len() == 2 =>
                {
                    args.push(n.to_string());
                    self.advance();
                    if matches!(self.peek(), Token::Comma) {
                        self.advance();
                    }
                }
                _ => {
                    return Err(parse_err(format!(
                        "Unexpected token in CALL args: {:?}",
                        self.peek()
                    )));
                }
            }
        }

        Ok(CallQuery {
            function_name: func_name,
            args,
        })
    }

    fn parse_match(&mut self) -> Result<MatchQuery, DbError> {
        self.advance(); // MATCH

        let patterns = self.parse_patterns()?;

        let where_clause = if self.check_ident("WHERE") {
            self.advance();
            Some(self.parse_where(0)?)
        } else {
            None
        };

        if !self.check_ident("RETURN") {
            return Err(parse_err("Expected RETURN".to_string()));
        }
        self.advance();
        let return_clause = self.parse_return()?;

        let order_by = if self.check_ident("ORDER") {
            self.advance();
            if !self.check_ident("BY") {
                return Err(parse_err("Expected BY after ORDER".to_string()));
            }
            self.advance();
            let var = self.expect_ident()?;
            self.expect_token(&Token::Dot)?;
            let field = self.expect_ident()?;
            let ascending = if self.check_ident("DESC") {
                self.advance();
                false
            } else {
                if self.check_ident("ASC") {
                    self.advance();
                }
                true
            };
            Some((var, field, ascending))
        } else {
            None
        };

        let limit = if self.check_ident("LIMIT") {
            self.advance();
            match self.advance() {
                Token::Int(n) => {
                    // Reject negative limits explicitly. `n as usize` on a
                    // negative i64 wraps to a huge positive value — the
                    // executor then silently treats `LIMIT -1` as "no limit"
                    // instead of rejecting the malformed query, which can
                    // mask off-by-one bugs in callers constructing queries
                    // dynamically.
                    if n < 0 {
                        return Err(parse_err(format!("LIMIT must be non-negative, got {}", n)));
                    }
                    Some(n as usize)
                }
                other => {
                    return Err(parse_err(format!(
                        "Expected integer after LIMIT, got {:?}",
                        other
                    )))
                }
            }
        } else {
            None
        };

        Ok(MatchQuery {
            patterns,
            where_clause,
            return_clause,
            order_by,
            limit,
        })
    }

    fn parse_patterns(&mut self) -> Result<Vec<Pattern>, DbError> {
        self.expect_token(&Token::LParen)?;
        let (var1, label1) = self.parse_node_inner()?;
        self.expect_token(&Token::RParen)?;

        // Check for relationship: -, <-, or ->
        if matches!(self.peek(), Token::Dash | Token::LAngle | Token::Arrow) {
            let (direction, rel_var, rel_type, hops) = self.parse_rel_and_direction()?;

            self.expect_token(&Token::LParen)?;
            let (var2, label2) = self.parse_node_inner()?;
            self.expect_token(&Token::RParen)?;

            Ok(vec![Pattern::Relationship {
                src_var: var1,
                src_label: label1,
                rel_var,
                rel_type,
                dst_var: var2,
                dst_label: label2,
                direction,
                hops,
            }])
        } else {
            Ok(vec![Pattern::Node {
                var: var1,
                label: label1,
            }])
        }
    }

    fn path_depth(&mut self) -> Result<usize, DbError> {
        match self.advance() {
            Token::Int(n) if (0..=32).contains(&n) => Ok(n as usize),
            _ => Err(parse_err(
                "Path lengths must be bounded integers between 0 and 32".into(),
            )),
        }
    }

    /// Parse a relationship pattern and determine direction.
    ///
    /// Handles:
    /// - `-[:TYPE]->`  => Outgoing (Dash [bracket] Arrow)
    /// - `<-[:TYPE]-`  => Incoming (LAngle Dash [bracket] Dash)
    /// - `-[:TYPE]-`   => Both (Dash [bracket] Dash)
    /// - `-->`         => Outgoing (no bracket)
    fn parse_rel_and_direction(&mut self) -> Result<ParsedRelationship, DbError> {
        let starts_incoming = if matches!(self.peek(), Token::LAngle) {
            self.advance(); // <
            true
        } else {
            false
        };

        // Expect Dash or Arrow
        let first = self.advance();
        match &first {
            Token::Dash => {}
            Token::Arrow if !starts_incoming => {
                // Just "->" with no bracket, meaning outgoing with no type
                return Ok((Direction::Outgoing, None, None, None));
            }
            _ => {
                return Err(parse_err(format!(
                    "Expected - in relationship, got {:?}",
                    first
                )));
            }
        }

        // Optional bracket with rel type
        let mut hops = None;
        let (rel_var, rel_type) = if matches!(self.peek(), Token::LBracket) {
            self.advance(); // [
            let mut rv = None;
            let mut rt = None;

            match self.peek().clone() {
                Token::Colon => {
                    self.advance();
                    rt = Some(self.expect_ident()?);
                }
                Token::Ident(_) => {
                    rv = Some(self.expect_ident()?);
                    if matches!(self.peek(), Token::Colon) {
                        self.advance();
                        rt = Some(self.expect_ident()?);
                    }
                }
                _ => {}
            }

            if matches!(self.peek(), Token::Star) {
                self.advance();
                let min = self.path_depth()?;
                let max = if matches!(self.peek(), Token::Dot) {
                    self.expect_token(&Token::Dot)?;
                    self.expect_token(&Token::Dot)?;
                    self.path_depth()?
                } else {
                    min
                };
                if min > max {
                    return Err(parse_err("Path minimum exceeds maximum".into()));
                }
                hops = Some((min, max));
            }
            self.expect_token(&Token::RBracket)?;
            (rv, rt)
        } else {
            (None, None)
        };

        // Now determine ending: Dash (both/incoming) or Arrow (outgoing)
        let end = self.advance();
        let direction = match &end {
            Token::Arrow => {
                if starts_incoming {
                    return Err(parse_err(
                        "Cannot have both <- and -> in same relationship".to_string(),
                    ));
                }
                Direction::Outgoing
            }
            Token::Dash => {
                if starts_incoming {
                    Direction::Incoming
                } else {
                    Direction::Both
                }
            }
            _ => {
                return Err(parse_err(format!(
                    "Expected - or -> at end of relationship, got {:?}",
                    end
                )));
            }
        };

        Ok((direction, rel_var, rel_type, hops))
    }

    fn parse_node_inner(&mut self) -> Result<(String, Option<String>), DbError> {
        let var = self.expect_ident()?;
        let label = if matches!(self.peek(), Token::Colon) {
            self.advance();
            Some(self.expect_ident()?)
        } else {
            None
        };
        Ok((var, label))
    }

    fn parse_where(&mut self, group_depth: usize) -> Result<WhereExpr, DbError> {
        let expr = self.parse_where_and(group_depth)?;
        if self.check_ident("OR") {
            self.advance();
            let right = self.parse_where(group_depth)?;
            Ok(WhereExpr::Or(Box::new(expr), Box::new(right)))
        } else {
            Ok(expr)
        }
    }

    fn parse_where_and(&mut self, group_depth: usize) -> Result<WhereExpr, DbError> {
        let negated = if self.check_ident("NOT") {
            self.advance();
            true
        } else {
            false
        };

        let mut expr = self.parse_where_atom(group_depth)?;

        if negated {
            expr = WhereExpr::Not(Box::new(expr));
        }

        if self.check_ident("AND") {
            self.advance();
            let right = self.parse_where_and(group_depth)?;
            Ok(WhereExpr::And(Box::new(expr), Box::new(right)))
        } else {
            Ok(expr)
        }
    }

    fn parse_where_atom(&mut self, group_depth: usize) -> Result<WhereExpr, DbError> {
        if matches!(self.peek(), Token::LParen) {
            if group_depth >= MAX_WHERE_GROUP_DEPTH {
                return Err(parse_err(format!(
                    "WHERE supports up to {MAX_WHERE_GROUP_DEPTH} nested groups"
                )));
            }
            self.advance();
            let expr = self.parse_where(group_depth + 1)?;
            self.expect_token(&Token::RParen)?;
            return Ok(expr);
        }
        let var = self.expect_ident()?;
        self.expect_token(&Token::Dot)?;
        let field = self.expect_ident()?;

        if self.check_ident("CONTAINS") {
            self.advance();
            match self.advance() {
                Token::Str(s) => Ok(WhereExpr::Contains(var, field, s)),
                other => Err(parse_err(format!(
                    "Expected string after CONTAINS, got {:?}",
                    other
                ))),
            }
        } else if self.check_ident("STARTS") {
            self.advance();
            if !self.check_ident("WITH") {
                return Err(parse_err("Expected WITH after STARTS".to_string()));
            }
            self.advance();
            match self.advance() {
                Token::Str(s) => Ok(WhereExpr::StartsWith(var, field, s)),
                other => Err(parse_err(format!(
                    "Expected string after STARTS WITH, got {:?}",
                    other
                ))),
            }
        } else if self.check_ident("ENDS") {
            self.advance();
            if !self.check_ident("WITH") {
                return Err(parse_err("Expected WITH after ENDS".to_string()));
            }
            self.advance();
            match self.advance() {
                Token::Str(s) => Ok(WhereExpr::EndsWith(var, field, s)),
                other => Err(parse_err(format!(
                    "Expected string after ENDS WITH, got {:?}",
                    other
                ))),
            }
        } else {
            let op = self.advance();
            if !matches!(
                op,
                Token::Eq | Token::NotEq | Token::LAngle | Token::RAngle | Token::Le | Token::Ge
            ) {
                return Err(parse_err(format!(
                    "Expected comparison operator, got {op:?}"
                )));
            }
            let negative = matches!(self.peek(), Token::Dash);
            if negative {
                self.advance();
            }
            let mut value = match self.advance() {
                Token::Str(s) => CypherValue::Str(s),
                Token::Int(n) => CypherValue::Int(n),
                Token::Float(f) => CypherValue::Float(f),
                Token::Ident(s) if s.eq_ignore_ascii_case("true") => CypherValue::Bool(true),
                Token::Ident(s) if s.eq_ignore_ascii_case("false") => CypherValue::Bool(false),
                other => {
                    return Err(parse_err(format!(
                        "Expected value after operator, got {:?}",
                        other
                    )))
                }
            };
            if negative {
                value = match value {
                    CypherValue::Int(n) => CypherValue::Int(n.checked_neg().ok_or_else(|| {
                        parse_err("Invalid numeric literal: negation overflows i64".to_string())
                    })?),
                    CypherValue::Float(n) => CypherValue::Float(-n),
                    _ => return Err(parse_err("Expected number after '-'".to_string())),
                };
            }
            Ok(match op {
                Token::NotEq => WhereExpr::NotEq(var, field, value),
                Token::LAngle => WhereExpr::Compare(var, field, Comparison::Lt, value),
                Token::RAngle => WhereExpr::Compare(var, field, Comparison::Gt, value),
                Token::Le => WhereExpr::Compare(var, field, Comparison::Le, value),
                Token::Ge => WhereExpr::Compare(var, field, Comparison::Ge, value),
                _ => WhereExpr::Eq(var, field, value),
            })
        }
    }

    fn parse_return(&mut self) -> Result<ReturnClause, DbError> {
        let distinct = if self.check_ident("DISTINCT") {
            self.advance();
            true
        } else {
            false
        };

        let mut items = Vec::new();
        loop {
            let item = self.parse_return_item()?;
            items.push(item);
            if matches!(self.peek(), Token::Comma) {
                self.advance();
            } else {
                break;
            }
        }
        Ok(ReturnClause { items, distinct })
    }

    fn parse_return_item(&mut self) -> Result<ReturnItem, DbError> {
        if self.check_ident("count") {
            self.advance();
            self.expect_token(&Token::LParen)?;
            let var = match self.advance() {
                Token::Ident(s) => s,
                Token::Star => "*".to_string(),
                other => {
                    return Err(parse_err(format!(
                        "Expected variable in count(), got {:?}",
                        other
                    )))
                }
            };
            self.expect_token(&Token::RParen)?;
            return Ok(ReturnItem::Count(var));
        }

        let var = self.expect_ident()?;
        if matches!(self.peek(), Token::Dot) {
            self.advance();
            let field = self.expect_ident()?;
            Ok(ReturnItem::Field(var, field))
        } else {
            Ok(ReturnItem::Var(var))
        }
    }
}

fn parse_err(msg: String) -> DbError {
    DbError::QueryError {
        query: String::new(),
        cause: format!("Cypher parse error: {msg}"),
    }
}

// ─── Executor ───────────────────────────────────────────────────────────

/// Indexes built over the graph for efficient query execution.
pub struct GraphIndexes {
    /// node_id -> vec of (target_id, relationship_type)
    pub outgoing: HashMap<String, Vec<(String, RelationshipType)>>,
    /// node_id -> vec of (source_id, relationship_type)
    pub incoming: HashMap<String, Vec<(String, RelationshipType)>>,
    /// label -> vec of node IDs
    pub label_index: HashMap<NodeLabel, Vec<String>>,
}

impl GraphIndexes {
    /// Build indexes from a `KnowledgeGraph`.
    pub fn build(graph: &KnowledgeGraph) -> Self {
        let mut outgoing: HashMap<String, Vec<(String, RelationshipType)>> = HashMap::new();
        let mut incoming: HashMap<String, Vec<(String, RelationshipType)>> = HashMap::new();
        let mut label_index: HashMap<NodeLabel, Vec<String>> = HashMap::new();

        for node in graph.iter_nodes() {
            label_index
                .entry(node.label)
                .or_default()
                .push(node.id.clone());
        }

        for rel in graph.iter_relationships() {
            outgoing
                .entry(rel.source_id.clone())
                .or_default()
                .push((rel.target_id.clone(), rel.rel_type));
            incoming
                .entry(rel.target_id.clone())
                .or_default()
                .push((rel.source_id.clone(), rel.rel_type));
        }

        Self {
            outgoing,
            incoming,
            label_index,
        }
    }
}

/// Execute a parsed Cypher statement against the graph.
pub fn execute(
    stmt: &CypherStatement,
    graph: &KnowledgeGraph,
    indexes: &GraphIndexes,
    fts_index: &super::fts::FtsIndex,
) -> Result<Vec<Value>, DbError> {
    match stmt {
        CypherStatement::Match(mq) => execute_match(mq, graph, indexes),
        CypherStatement::Call(cq) => execute_call(cq, graph, fts_index),
    }
}

fn execute_call(
    cq: &CallQuery,
    graph: &KnowledgeGraph,
    fts_index: &super::fts::FtsIndex,
) -> Result<Vec<Value>, DbError> {
    if cq.function_name.eq_ignore_ascii_case("QUERY_FTS_INDEX") {
        if !(2..=3).contains(&cq.args.len()) {
            return Err(DbError::QueryError {
                query: format!("CALL {}(...)", cq.function_name),
                cause:
                    "QUERY_FTS_INDEX requires 2 or 3 arguments: index_name, query, optional limit"
                        .to_string(),
            });
        }

        let table_name = &cq.args[0];
        let query_text = &cq.args[1];
        let table_filter =
            super::fts::parse_fts_table_filter(table_name).ok_or_else(|| DbError::QueryError {
                query: format!("CALL {}(...)", cq.function_name),
                cause: format!("Unknown FTS index: {table_name}"),
            })?;
        let limit = match cq.args.get(2) {
            Some(argument) => argument.parse::<usize>().map_err(|_| DbError::QueryError {
                query: format!("CALL {}(...)", cq.function_name),
                cause: format!("Invalid FTS limit '{argument}': expected a non-negative integer"),
            })?,
            None => 100,
        };

        let results = fts_index.search(graph, query_text, Some(&table_filter), limit);

        Ok(results.iter().map(super::fts::fts_result_to_json).collect())
    } else {
        Err(DbError::QueryError {
            query: format!("CALL {}", cq.function_name),
            cause: format!("Unknown function: {}", cq.function_name),
        })
    }
}

struct Binding<'a> {
    nodes: HashMap<String, String>,
    relationships: HashMap<String, &'a GraphRelationship>,
    paths: HashMap<String, Vec<&'a GraphRelationship>>,
}

type RelationshipAdjacency<'a> = HashMap<&'a str, Vec<&'a GraphRelationship>>;
/// Enumerate bounded trails: an edge may appear only once in each path.
/// A shared work budget fails explicitly rather than silently truncating paths.
fn bounded_paths<'a>(
    start: &str,
    hops: (usize, usize),
    direction: Direction,
    rel_type: Option<RelationshipType>,
    adjacency: (&RelationshipAdjacency<'a>, &RelationshipAdjacency<'a>),
    work: &mut usize,
    mut visit: impl FnMut(&str, &[&'a GraphRelationship]) -> bool,
) -> Result<(), DbError> {
    let (outgoing, incoming) = adjacency;
    let mut stack = vec![(start.to_owned(), Vec::<&GraphRelationship>::new())];
    while let Some((node, path)) = stack.pop() {
        if path.len() >= hops.0 && !visit(&node, &path) {
            break;
        }
        if path.len() == hops.1 {
            continue;
        }
        let mut next = Vec::new();
        if direction != Direction::Incoming {
            if let Some(edges) = outgoing.get(node.as_str()) {
                next.extend(edges.iter().map(|edge| (*edge, &edge.target_id)));
            }
        }
        if direction != Direction::Outgoing {
            if let Some(edges) = incoming.get(node.as_str()) {
                next.extend(edges.iter().map(|edge| (*edge, &edge.source_id)));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for (edge, target) in next {
            if rel_type.is_some_and(|rt| rt != edge.rel_type)
                || !seen.insert(&edge.id)
                || path.iter().any(|used| used.id == edge.id)
            {
                continue;
            }
            *work += 1;
            if *work > 100_000 {
                return Err(DbError::QueryError {
                    query: "bounded path traversal".into(),
                    cause: "Path traversal exceeded 100000 expansions; narrow the query".into(),
                });
            }
            let mut trail = path.clone();
            trail.push(edge);
            stack.push((target.clone(), trail));
        }
    }
    Ok(())
}

fn execute_match(
    mq: &MatchQuery,
    graph: &KnowledgeGraph,
    indexes: &GraphIndexes,
) -> Result<Vec<Value>, DbError> {
    // Determine what variables are bound and collect candidate bindings.
    // Keep node and relationship identities separate, even if IDs coincide.
    let mut bindings: Vec<Binding<'_>> = Vec::new();
    let mut outgoing_relationships: HashMap<&str, Vec<&GraphRelationship>> = HashMap::new();
    let mut incoming_relationships: HashMap<&str, Vec<&GraphRelationship>> = HashMap::new();
    // The public adjacency index contains endpoint/type pairs, but RETURN r
    // needs the actual edge identity (including parallel edges and metadata).
    if mq.patterns.iter().any(|p| {
        matches!(
            p,
            Pattern::Relationship {
                rel_var: Some(_),
                ..
            } | Pattern::Relationship { hops: Some(_), .. }
        )
    }) {
        for relationship in graph.iter_relationships() {
            outgoing_relationships
                .entry(&relationship.source_id)
                .or_default()
                .push(relationship);
            incoming_relationships
                .entry(&relationship.target_id)
                .or_default()
                .push(relationship);
        }
    }

    let early_limit = if matches!(
        &mq.patterns[..],
        [Pattern::Relationship { hops: Some(_), .. }]
    ) && mq.order_by.is_none()
        && !mq.return_clause.distinct
        && !mq
            .return_clause
            .items
            .iter()
            .any(|item| matches!(item, ReturnItem::Count(_)))
    {
        mq.limit
    } else {
        None
    };
    if early_limit == Some(0) {
        return Ok(Vec::new());
    }

    let mut traversal_work = 0usize;
    'patterns: for pattern in &mq.patterns {
        match pattern {
            Pattern::Node { var, label } => {
                let candidates = get_label_candidates(label.as_deref(), indexes, graph);
                for node_id in candidates {
                    let mut b = HashMap::new();
                    b.insert(var.clone(), node_id);
                    bindings.push(Binding {
                        nodes: b,
                        relationships: HashMap::new(),
                        paths: HashMap::new(),
                    });
                }
            }
            Pattern::Relationship {
                src_var,
                src_label,
                rel_var,
                rel_type,
                dst_var,
                dst_label,
                direction,
                hops,
            } => {
                // Get source candidates
                let src_candidates = get_label_candidates(src_label.as_deref(), indexes, graph);

                let rel_type_filter = rel_type
                    .as_deref()
                    .and_then(RelationshipType::from_str_type);
                // An unknown requested type has no edges, just like an
                // unknown node label. Only an absent type means no filter.
                if rel_type.is_some() && rel_type_filter.is_none() {
                    continue;
                }

                for src_id in &src_candidates {
                    if let Some(hops) = hops {
                        if let Some(expr @ WhereExpr::Eq(var, ..)) = &mq.where_clause {
                            if var == src_var && src_var != dst_var && rel_var.as_ref() != Some(var)
                            {
                                let source = Binding {
                                    nodes: HashMap::from([(src_var.clone(), src_id.clone())]),
                                    relationships: HashMap::new(),
                                    paths: HashMap::new(),
                                };
                                if !eval_where(expr, &source, graph) {
                                    continue;
                                }
                            }
                        }
                        bounded_paths(
                            src_id,
                            *hops,
                            *direction,
                            rel_type_filter,
                            (&outgoing_relationships, &incoming_relationships),
                            &mut traversal_work,
                            |tid, path| {
                                if dst_label.as_deref().is_some_and(|label| {
                                    graph
                                        .get_node(tid)
                                        .is_none_or(|n| n.label.as_str() != label)
                                }) || (src_var == dst_var && src_id != tid)
                                {
                                    return true;
                                }
                                let binding = Binding {
                                    nodes: HashMap::from([
                                        (src_var.clone(), src_id.clone()),
                                        (dst_var.clone(), tid.to_owned()),
                                    ]),
                                    relationships: HashMap::new(),
                                    paths: rel_var
                                        .iter()
                                        .map(|var| (var.clone(), path.to_vec()))
                                        .collect(),
                                };
                                if early_limit.is_some()
                                    && mq
                                        .where_clause
                                        .as_ref()
                                        .is_some_and(|expr| !eval_where(expr, &binding, graph))
                                {
                                    return true;
                                }
                                bindings.push(binding);
                                early_limit.is_none_or(|limit| bindings.len() < limit)
                            },
                        )?;
                        if early_limit.is_some_and(|limit| bindings.len() == limit) {
                            break 'patterns;
                        }
                        continue;
                    }
                    let neighbors = match direction {
                        Direction::Outgoing => indexes.outgoing.get(src_id.as_str()),
                        Direction::Incoming => indexes.incoming.get(src_id.as_str()),
                        Direction::Both => None, // handle below
                    };

                    let mut targets: Vec<(String, Option<&GraphRelationship>)> = Vec::new();

                    if rel_var.is_some() {
                        if *direction != Direction::Incoming {
                            if let Some(edges) = outgoing_relationships.get(src_id.as_str()) {
                                for edge in edges {
                                    if rel_type_filter.is_none_or(|f| f == edge.rel_type) {
                                        targets.push((edge.target_id.clone(), Some(edge)));
                                    }
                                }
                            }
                        }
                        if *direction != Direction::Outgoing {
                            if let Some(edges) = incoming_relationships.get(src_id.as_str()) {
                                for edge in edges {
                                    if rel_type_filter.is_none_or(|f| f == edge.rel_type) {
                                        targets.push((edge.source_id.clone(), Some(edge)));
                                    }
                                }
                            }
                        }
                    } else if *direction == Direction::Both {
                        // Union of outgoing and incoming
                        if let Some(out) = indexes.outgoing.get(src_id.as_str()) {
                            for (tid, rt) in out {
                                if rel_type_filter.is_none_or(|f| f == *rt) {
                                    targets.push((tid.clone(), None));
                                }
                            }
                        }
                        if let Some(inc) = indexes.incoming.get(src_id.as_str()) {
                            for (tid, rt) in inc {
                                if rel_type_filter.is_none_or(|f| f == *rt) {
                                    targets.push((tid.clone(), None));
                                }
                            }
                        }
                    } else if let Some(edges) = neighbors {
                        for (tid, rt) in edges {
                            if rel_type_filter.is_none_or(|f| f == *rt) {
                                targets.push((tid.clone(), None));
                            }
                        }
                    }

                    // Filter targets by dst_label
                    for (tid, relationship) in targets {
                        if let Some(dl) = dst_label.as_deref() {
                            if let Some(node) = graph.get_node(&tid) {
                                if node.label.as_str() != dl {
                                    continue;
                                }
                            } else {
                                continue;
                            }
                        }
                        let mut b = HashMap::new();
                        b.insert(src_var.clone(), src_id.clone());
                        b.insert(dst_var.clone(), tid);
                        let mut relationships = HashMap::new();
                        if let (Some(var), Some(relationship)) = (rel_var, relationship) {
                            relationships.insert(var.clone(), relationship);
                        }
                        bindings.push(Binding {
                            nodes: b,
                            relationships,
                            paths: HashMap::new(),
                        });
                    }
                }
            }
        }
    }

    // Apply WHERE clause filter
    if early_limit.is_none() {
        if let Some(where_expr) = &mq.where_clause {
            bindings.retain(|b| eval_where(where_expr, b, graph));
        }
    }

    // Special case: count aggregation (BEFORE ORDER BY and LIMIT, per SQL semantics)
    // COUNT(*) should count all matching rows, not limited rows.
    if mq.return_clause.items.len() == 1 {
        if let ReturnItem::Count(ref _var) = mq.return_clause.items[0] {
            let total_count = bindings.len();
            let mut map = serde_json::Map::new();
            map.insert("count".to_string(), serde_json::json!(total_count));
            return Ok(vec![Value::Object(map)]);
        }
    }

    // Apply DISTINCT: deduplicate bindings based on projected return values
    if mq.return_clause.distinct {
        let mut seen = std::collections::HashSet::new();
        bindings.retain(|b| {
            let key: Vec<String> = mq
                .return_clause
                .items
                .iter()
                .map(|item| match item {
                    ReturnItem::Var(var) if b.paths.contains_key(var) => serde_json::to_string(
                        &b.paths[var].iter().map(|r| &r.id).collect::<Vec<_>>(),
                    )
                    .unwrap(),
                    ReturnItem::Var(var) => b
                        .relationships
                        .get(var)
                        .map(|relationship| relationship.id.clone())
                        .or_else(|| b.nodes.get(var).cloned())
                        .unwrap_or_default(),
                    ReturnItem::Field(var, field) => {
                        binding_field_value(b, graph, var, field).to_string()
                    }
                    ReturnItem::Count(_) => String::new(),
                })
                .collect();
            seen.insert(key)
        });
    }

    // Apply ORDER BY
    if let Some((var, field, ascending)) = &mq.order_by {
        // Compare using a "tagged" ordering so the comparator is a *total
        // order*. The previous version fell through to lexical comparison
        // whenever either value failed to parse as f64 — which, combined
        // with using numeric comparison when both parsed, produced a
        // non-transitive comparator for mixed data. Counter-example that
        // used to return garbage / panic in debug:
        //   a = "9"   (numeric 9)
        //   b = "100" (numeric 100)
        //   c = "1a"  (not numeric)
        //   cmp(a,b) = Less    (both numeric: 9 < 100)
        //   cmp(b,c) = Less    (lexical: '0' < 'a')
        //   cmp(a,c) = Greater (lexical: '9' > '1')
        // Transitivity requires a < c, but we got a > c. Rust's sort_by
        // requires a total order and may panic for an invalid comparator.
        //
        // Fix: put every value into one of two classes (numeric, string)
        // and compare classes first. Within a class the comparison is
        // homogeneous; total_cmp also orders NaN and signed zero. Numeric values
        // sort together numerically; non-numeric values sort together
        // lexicographically; numerics come first so `ORDER BY` on a
        // column of mostly-numbers keeps numeric semantics.
        bindings.sort_by(|a, b| {
            let va = binding_field_str(a, graph, var, field);
            let vb = binding_field_str(b, graph, var, field);
            let a_str = va.as_deref().unwrap_or("");
            let b_str = vb.as_deref().unwrap_or("");
            let a_num = a_str.parse::<f64>().ok();
            let b_num = b_str.parse::<f64>().ok();
            let cmp = match (a_num, b_num) {
                (Some(na), Some(nb)) => na.total_cmp(&nb),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a_str.cmp(b_str),
            };
            if *ascending {
                cmp
            } else {
                cmp.reverse()
            }
        });
    }

    // Apply LIMIT (after count, after order by)
    if let Some(limit) = mq.limit {
        bindings.truncate(limit);
    }

    // Project RETURN clause
    let mut rows: Vec<Value> = Vec::new();

    for binding in &bindings {
        let mut row = serde_json::Map::new();
        for item in &mq.return_clause.items {
            match item {
                ReturnItem::Var(var) => {
                    if let Some(path) = binding.paths.get(var) {
                        row.insert(
                            var.clone(),
                            serde_json::to_value(path).expect("Path is serializable"),
                        );
                    } else if let Some(relationship) = binding.relationships.get(var) {
                        row.insert(
                            var.clone(),
                            serde_json::to_value(relationship)
                                .expect("GraphRelationship is JSON serializable"),
                        );
                    } else if let Some(node_id) = binding.nodes.get(var) {
                        if let Some(node) = graph.get_node(node_id) {
                            let node_json = node_to_json(node);
                            row.insert(var.clone(), node_json);
                        }
                    }
                }
                ReturnItem::Field(var, field) => {
                    let key = format!("{}.{}", var, field);
                    row.insert(key, binding_field_value(binding, graph, var, field));
                }
                ReturnItem::Count(_) => {
                    // Already handled above
                }
            }
        }
        rows.push(Value::Object(row));
    }

    Ok(rows)
}

fn get_label_candidates(
    label: Option<&str>,
    indexes: &GraphIndexes,
    graph: &KnowledgeGraph,
) -> Vec<String> {
    if let Some(label_str) = label {
        if let Some(nl) = NodeLabel::from_str_label(label_str) {
            indexes.label_index.get(&nl).cloned().unwrap_or_default()
        } else {
            Vec::new()
        }
    } else {
        // No label filter: all nodes
        graph.iter_nodes().map(|n| n.id.clone()).collect()
    }
}

fn eval_where(expr: &WhereExpr, binding: &Binding<'_>, graph: &KnowledgeGraph) -> bool {
    // Lift each atomic path predicate over all edges. An empty path does
    // not satisfy a property predicate (including inequality).
    let var = match expr {
        WhereExpr::Eq(var, ..)
        | WhereExpr::NotEq(var, ..)
        | WhereExpr::Compare(var, ..)
        | WhereExpr::Contains(var, ..)
        | WhereExpr::StartsWith(var, ..)
        | WhereExpr::EndsWith(var, ..) => Some(var),
        _ => None,
    };
    if let Some(var) = var {
        if let Some(path) = binding.paths.get(var) {
            return !path.is_empty()
                && path.iter().all(|relationship| {
                    let edge_binding = Binding {
                        nodes: HashMap::new(),
                        relationships: HashMap::from([(var.clone(), *relationship)]),
                        paths: HashMap::new(),
                    };
                    eval_where(expr, &edge_binding, graph)
                });
        }
    }
    match expr {
        WhereExpr::Eq(var, field, value) | WhereExpr::NotEq(var, field, value) => {
            let expected = match value {
                CypherValue::Str(s) => s.clone(),
                CypherValue::Int(n) => n.to_string(),
                CypherValue::Float(n) => n.to_string(),
                CypherValue::Bool(b) => b.to_string(),
            };
            binding_field_str(binding, graph, var, field).is_some_and(|actual| {
                if matches!(expr, WhereExpr::Eq(..)) {
                    actual == expected
                } else {
                    actual != expected
                }
            })
        }
        WhereExpr::Compare(var, field, op, value) => {
            let actual = binding_field_value(binding, graph, var, field);
            let ordering = match (&actual, value) {
                (Value::String(a), CypherValue::Str(b)) => Some(a.cmp(b)),
                (Value::Number(a), CypherValue::Int(b)) => {
                    if let Some(a) = a.as_i64() {
                        Some(a.cmp(b))
                    } else if let Some(a) = a.as_u64() {
                        Some(if *b < 0 {
                            std::cmp::Ordering::Greater
                        } else {
                            a.cmp(&(*b as u64))
                        })
                    } else {
                        a.as_f64().and_then(|a| a.partial_cmp(&(*b as f64)))
                    }
                }
                (Value::Number(a), CypherValue::Float(b)) => {
                    a.as_f64().and_then(|a| a.partial_cmp(b))
                }
                _ => None, // Missing values and incompatible types do not match.
            };
            ordering.is_some_and(|order| match op {
                Comparison::Lt => order.is_lt(),
                Comparison::Gt => order.is_gt(),
                Comparison::Le => !order.is_gt(),
                Comparison::Ge => !order.is_lt(),
            })
        }
        WhereExpr::Contains(var, field, text) => {
            binding_field_str(binding, graph, var, field).is_some_and(|s| s.contains(text))
        }
        WhereExpr::StartsWith(var, field, text) => {
            binding_field_str(binding, graph, var, field).is_some_and(|s| s.starts_with(text))
        }
        WhereExpr::EndsWith(var, field, text) => {
            binding_field_str(binding, graph, var, field).is_some_and(|s| s.ends_with(text))
        }
        WhereExpr::And(left, right) => {
            eval_where(left, binding, graph) && eval_where(right, binding, graph)
        }
        WhereExpr::Or(left, right) => {
            eval_where(left, binding, graph) || eval_where(right, binding, graph)
        }
        WhereExpr::Not(inner) => !eval_where(inner, binding, graph),
    }
}

fn relationship_field_value(relationship: &GraphRelationship, field: &str) -> Value {
    let field = match field {
        "source_id" => "sourceId",
        "target_id" => "targetId",
        "rel_type" => "type",
        _ => field,
    };
    serde_json::to_value(relationship)
        .ok()
        .and_then(|v| v.get(field).cloned())
        .unwrap_or(Value::Null)
}

fn binding_field_value(
    binding: &Binding<'_>,
    graph: &KnowledgeGraph,
    var: &str,
    field: &str,
) -> Value {
    if let Some(path) = binding.paths.get(var) {
        if path.len() == 1 {
            relationship_field_value(path[0], field)
        } else {
            Value::Array(
                path.iter()
                    .map(|r| relationship_field_value(r, field))
                    .collect(),
            )
        }
    } else if let Some(relationship) = binding.relationships.get(var) {
        relationship_field_value(relationship, field)
    } else {
        binding
            .nodes
            .get(var)
            .map(|id| get_field_value(graph, id, field))
            .unwrap_or(Value::Null)
    }
}
fn binding_field_str(
    binding: &Binding<'_>,
    graph: &KnowledgeGraph,
    var: &str,
    field: &str,
) -> Option<String> {
    if binding.relationships.contains_key(var) || binding.paths.contains_key(var) {
        match binding_field_value(binding, graph, var, field) {
            Value::Null => None,
            Value::String(s) => Some(s),
            other => Some(other.to_string()),
        }
    } else {
        binding
            .nodes
            .get(var)
            .and_then(|id| graph.get_node(id))
            .and_then(|node| get_node_field_str(node, field))
    }
}

/// Short TodoMarker property names used by agents and the CLI.
fn todo_field_alias<'a>(node: &GraphNode, field: &'a str) -> &'a str {
    if node.label != NodeLabel::TodoMarker {
        return field;
    }
    match field {
        "file" => "filePath",
        "line" => "startLine",
        "text" => "todoText",
        _ => field,
    }
}

fn get_node_field_str(node: &GraphNode, field: &str) -> Option<String> {
    let field = todo_field_alias(node, field);
    // Hot fields are short-circuited so neither WHERE evaluation nor ORDER BY
    // pays the cost of serializing the entire NodeProperties struct (~40
    // optional fields) per row. We also accept both `snake_case` (the Rust
    // field name) and `camelCase` (the serde-renamed JSON form) so queries
    // generated by either side of the codebase resolve identically — the
    // code-explorer-query executor already does this aliasing.
    match field {
        "_label" | "label" => Some(node.label.as_str().to_string()),
        "_id" | "id" => Some(node.id.clone()),
        "name" => Some(node.properties.name.clone()),
        "file_path" | "filePath" => Some(node.properties.file_path.clone()),
        "start_line" | "startLine" => node.properties.start_line.map(|v| v.to_string()),
        "end_line" | "endLine" => node.properties.end_line.map(|v| v.to_string()),
        _ => {
            let val = serde_json::to_value(&node.properties).ok()?;
            // Try the requested key first, then fall back to the camelCase
            // form for snake_case input (and vice versa) so any uncovered
            // field is also accessible by either casing.
            let resolved = val.get(field).or_else(|| {
                if field.contains('_') {
                    let mut camel = String::with_capacity(field.len());
                    let mut upper_next = false;
                    for c in field.chars() {
                        if c == '_' {
                            upper_next = true;
                        } else if upper_next {
                            camel.push(c.to_ascii_uppercase());
                            upper_next = false;
                        } else {
                            camel.push(c);
                        }
                    }
                    val.get(camel)
                } else {
                    None
                }
            })?;
            match resolved {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                Value::Bool(b) => Some(b.to_string()),
                Value::Null => None,
                other => Some(other.to_string()),
            }
        }
    }
}

fn get_field_value(graph: &KnowledgeGraph, node_id: &str, field: &str) -> Value {
    if let Some(node) = graph.get_node(node_id) {
        // Mirror the same hot-field + aliasing logic as get_node_field_str so
        // RETURN expressions and ORDER BY agree on which keys exist.
        let field = todo_field_alias(node, field);
        match field {
            "_label" | "label" => Value::String(node.label.as_str().to_string()),
            "_id" | "id" => Value::String(node.id.clone()),
            "name" => Value::String(node.properties.name.clone()),
            "file_path" | "filePath" => Value::String(node.properties.file_path.clone()),
            "start_line" | "startLine" => node
                .properties
                .start_line
                .map(|v| Value::Number(v.into()))
                .unwrap_or(Value::Null),
            "end_line" | "endLine" => node
                .properties
                .end_line
                .map(|v| Value::Number(v.into()))
                .unwrap_or(Value::Null),
            _ => {
                let val = serde_json::to_value(&node.properties).unwrap_or(Value::Null);
                if let Some(v) = val.get(field) {
                    v.clone()
                } else if field.contains('_') {
                    let mut camel = String::with_capacity(field.len());
                    let mut upper_next = false;
                    for c in field.chars() {
                        if c == '_' {
                            upper_next = true;
                        } else if upper_next {
                            camel.push(c.to_ascii_uppercase());
                            upper_next = false;
                        } else {
                            camel.push(c);
                        }
                    }
                    val.get(camel).cloned().unwrap_or(Value::Null)
                } else {
                    Value::Null
                }
            }
        }
    } else {
        Value::Null
    }
}

fn node_to_json(node: &GraphNode) -> Value {
    let mut map = match serde_json::to_value(&node.properties) {
        Ok(Value::Object(m)) => m,
        _ => serde_json::Map::new(),
    };
    map.insert(
        "_label".to_string(),
        Value::String(node.label.as_str().to_string()),
    );
    map.insert("_id".to_string(), Value::String(node.id.clone()));
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use code_explorer_core::graph::types::*;

    fn make_test_graph() -> KnowledgeGraph {
        let mut g = KnowledgeGraph::new();

        g.add_node(GraphNode {
            id: "Function:src/auth.ts:handleLogin".to_string(),
            label: NodeLabel::Function,
            properties: NodeProperties {
                name: "handleLogin".to_string(),
                file_path: "src/auth.ts".to_string(),
                start_line: Some(10),
                end_line: Some(30),
                ..Default::default()
            },
        });

        g.add_node(GraphNode {
            id: "Function:src/auth.ts:validateToken".to_string(),
            label: NodeLabel::Function,
            properties: NodeProperties {
                name: "validateToken".to_string(),
                file_path: "src/auth.ts".to_string(),
                start_line: Some(35),
                end_line: Some(50),
                ..Default::default()
            },
        });

        g.add_node(GraphNode {
            id: "Class:src/user.ts:UserService".to_string(),
            label: NodeLabel::Class,
            properties: NodeProperties {
                name: "UserService".to_string(),
                file_path: "src/user.ts".to_string(),
                start_line: Some(1),
                end_line: Some(100),
                ..Default::default()
            },
        });

        g.add_node(GraphNode {
            id: "Function:src/user.ts:getUser".to_string(),
            label: NodeLabel::Function,
            properties: NodeProperties {
                name: "getUser".to_string(),
                file_path: "src/user.ts".to_string(),
                start_line: Some(50),
                end_line: Some(70),
                ..Default::default()
            },
        });

        // Relationships
        g.add_relationship(GraphRelationship {
            id: "r1".to_string(),
            source_id: "Function:src/auth.ts:handleLogin".to_string(),
            target_id: "Function:src/auth.ts:validateToken".to_string(),
            rel_type: RelationshipType::Calls,
            confidence: 1.0,
            reason: "exact".to_string(),
            step: None,
        });

        g.add_relationship(GraphRelationship {
            id: "r2".to_string(),
            source_id: "Function:src/auth.ts:handleLogin".to_string(),
            target_id: "Function:src/user.ts:getUser".to_string(),
            rel_type: RelationshipType::Calls,
            confidence: 0.9,
            reason: "fuzzy".to_string(),
            step: None,
        });

        g.add_relationship(GraphRelationship {
            id: "r3".to_string(),
            source_id: "Class:src/user.ts:UserService".to_string(),
            target_id: "Function:src/user.ts:getUser".to_string(),
            rel_type: RelationshipType::HasMethod,
            confidence: 1.0,
            reason: "ast".to_string(),
            step: None,
        });

        g
    }

    fn complete_graph(size: usize) -> KnowledgeGraph {
        let mut graph = KnowledgeGraph::new();
        for i in 0..size {
            graph.add_node(GraphNode {
                id: format!("f{i}"),
                label: NodeLabel::Function,
                properties: NodeProperties {
                    name: format!("f{i}"),
                    ..Default::default()
                },
            });
        }
        for i in 0..size {
            for j in 0..size {
                if i != j {
                    graph.add_relationship(GraphRelationship {
                        id: format!("{i}-{j}"),
                        source_id: format!("f{i}"),
                        target_id: format!("f{j}"),
                        rel_type: RelationshipType::Calls,
                        confidence: 1.0,
                        reason: String::new(),
                        step: None,
                    });
                }
            }
        }
        graph
    }

    fn guarded_query(size: usize, query: &'static str) -> Result<Vec<Value>, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let graph = complete_graph(size);
            let indexes = GraphIndexes::build(&graph);
            let fts = super::super::fts::FtsIndex::new();
            let result =
                execute(&parse(query).unwrap(), &graph, &indexes, &fts).map_err(|e| e.to_string());
            let _ = tx.send(result);
        });
        // Le budget de 100 000 expansions rend le résultat déterministe : sans
        // arrêt sur LIMIT ni budget, le parcours d'un graphe complet à 7 nœuds
        // sur 16 sauts ne finit pas. Le délai ne sert qu'à détecter ce blocage ;
        // une seconde ne suffisait pas à une compilation debug sur un poste
        // chargé (1,09 s observé le 30 novembre 2026).
        rx.recv_timeout(std::time::Duration::from_secs(30))
            .expect("variable-length query exceeded thirty seconds")
    }

    #[test]
    fn variable_length_limit_is_fast_on_complete_graphs() {
        for size in [5, 7] {
            let rows = guarded_query(
                size,
                "MATCH (a)-[:CALLS*1..16]->(b) WHERE a.name='f0' RETURN b.name LIMIT 1",
            )
            .unwrap();
            assert_eq!(rows.len(), 1);
        }
    }

    #[test]
    fn variable_length_budget_exhaustion_is_reported() {
        let error = guarded_query(
            7,
            "MATCH (a)-[:CALLS*1..16]->(b) WHERE a.name='f0' RETURN b.name ORDER BY b.name LIMIT 1",
        )
        .unwrap_err();
        assert!(
            error.contains("Path traversal exceeded 100000 expansions"),
            "{error}"
        );
    }

    #[test]
    fn variable_length_limit_preserves_filter_distinct_count_and_order() {
        let graph = complete_graph(3);
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();
        let run = |query| execute(&parse(query).unwrap(), &graph, &indexes, &fts).unwrap();
        let rows = run(
            "MATCH (a)-[:CALLS*1..2]->(b) WHERE a.name='f0' AND b.name='f1' RETURN b.name LIMIT 1",
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["b.name"], "f1");
        let rows = run(
            "MATCH (a)-[p:CALLS*1..2]->(b) WHERE a.name='f0' AND p.confidence >= 1 RETURN p LIMIT 1",
        );
        assert!(!rows[0]["p"].as_array().unwrap().is_empty());
        let rows = run("MATCH (a)-[:CALLS*1..2]->(b) RETURN b.name LIMIT 0");
        assert!(rows.is_empty());
        let rows =
            run("MATCH (a)-[:CALLS*1..2]->(b) WHERE a.name='f0' RETURN DISTINCT b.name LIMIT 3");
        assert_eq!(rows.len(), 3);
        let rows = run("MATCH (a)-[:CALLS*1..2]->(b) WHERE a.name='f0' RETURN count(b) LIMIT 1");
        assert_eq!(rows[0]["count"], 6);
        let rows = run(
            "MATCH (a)-[:CALLS*1..2]->(b) WHERE a.name='f0' RETURN b.name ORDER BY b.name LIMIT 1",
        );
        assert_eq!(rows[0]["b.name"], "f0");
    }

    #[test]
    fn test_parse_simple_match() {
        let stmt = parse("MATCH (n:Function) RETURN n").unwrap();
        match stmt {
            CypherStatement::Match(mq) => {
                assert_eq!(mq.patterns.len(), 1);
                match &mq.patterns[0] {
                    Pattern::Node { var, label } => {
                        assert_eq!(var, "n");
                        assert_eq!(label.as_deref(), Some("Function"));
                    }
                    _ => panic!("Expected Node pattern"),
                }
                assert!(mq.where_clause.is_none());
                assert_eq!(mq.return_clause.items.len(), 1);
            }
            _ => panic!("Expected Match statement"),
        }
    }

    #[test]
    fn test_parse_match_with_where() {
        let stmt = parse("MATCH (n:Function) WHERE n.name = 'handleLogin' RETURN n").unwrap();
        match stmt {
            CypherStatement::Match(mq) => {
                assert!(mq.where_clause.is_some());
                match mq.where_clause.unwrap() {
                    WhereExpr::Eq(var, field, CypherValue::Str(val)) => {
                        assert_eq!(var, "n");
                        assert_eq!(field, "name");
                        assert_eq!(val, "handleLogin");
                    }
                    _ => panic!("Expected Eq expression"),
                }
            }
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_parse_match_with_contains() {
        let stmt = parse("MATCH (n:Function) WHERE n.name CONTAINS 'handle' RETURN n").unwrap();
        match stmt {
            CypherStatement::Match(mq) => match mq.where_clause.unwrap() {
                WhereExpr::Contains(var, field, text) => {
                    assert_eq!(var, "n");
                    assert_eq!(field, "name");
                    assert_eq!(text, "handle");
                }
                _ => panic!("Expected Contains"),
            },
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_parse_relationship() {
        let stmt =
            parse("MATCH (n)-[:CALLS]->(m) WHERE n.name = 'handleLogin' RETURN m.name").unwrap();
        match stmt {
            CypherStatement::Match(mq) => match &mq.patterns[0] {
                Pattern::Relationship {
                    src_var,
                    rel_type,
                    dst_var,
                    direction,
                    ..
                } => {
                    assert_eq!(src_var, "n");
                    assert_eq!(dst_var, "m");
                    assert_eq!(rel_type.as_deref(), Some("CALLS"));
                    assert_eq!(*direction, Direction::Outgoing);
                }
                _ => panic!("Expected Relationship pattern"),
            },
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_parse_limit() {
        let stmt = parse("MATCH (n:Function) RETURN n LIMIT 5").unwrap();
        match stmt {
            CypherStatement::Match(mq) => {
                assert_eq!(mq.limit, Some(5));
            }
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_parse_order_by() {
        let stmt = parse("MATCH (n:Function) RETURN n ORDER BY n.name DESC LIMIT 10").unwrap();
        match stmt {
            CypherStatement::Match(mq) => {
                let (var, field, ascending) = mq.order_by.unwrap();
                assert_eq!(var, "n");
                assert_eq!(field, "name");
                assert!(!ascending);
                assert_eq!(mq.limit, Some(10));
            }
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_parse_count() {
        let stmt = parse("MATCH (n:Function) RETURN count(n)").unwrap();
        match stmt {
            CypherStatement::Match(mq) => {
                assert_eq!(mq.return_clause.items.len(), 1);
                match &mq.return_clause.items[0] {
                    ReturnItem::Count(var) => assert_eq!(var, "n"),
                    _ => panic!("Expected Count"),
                }
            }
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_parse_call_fts() {
        let stmt = parse("CALL QUERY_FTS_INDEX('fts_Function', 'auth')").unwrap();
        match stmt {
            CypherStatement::Call(cq) => {
                assert_eq!(cq.function_name, "QUERY_FTS_INDEX");
                assert_eq!(cq.args, vec!["fts_Function", "auth"]);
            }
            _ => panic!("Expected Call"),
        }
    }

    #[test]
    fn test_parse_projected_return() {
        let stmt =
            parse("MATCH (n)-[:CALLS]->(m) WHERE n.name = 'handleLogin' RETURN m.name, m.filePath")
                .unwrap();
        match stmt {
            CypherStatement::Match(mq) => {
                assert_eq!(mq.return_clause.items.len(), 2);
                match &mq.return_clause.items[0] {
                    ReturnItem::Field(var, field) => {
                        assert_eq!(var, "m");
                        assert_eq!(field, "name");
                    }
                    _ => panic!("Expected Field"),
                }
                match &mq.return_clause.items[1] {
                    ReturnItem::Field(var, field) => {
                        assert_eq!(var, "m");
                        assert_eq!(field, "filePath");
                    }
                    _ => panic!("Expected Field"),
                }
            }
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_execute_label_scan() {
        let graph = make_test_graph();
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();

        let stmt = parse("MATCH (n:Function) RETURN n").unwrap();
        let results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        // Should find 3 Function nodes
        assert_eq!(results.len(), 3);
    }

    #[test]
    fn test_execute_where_eq() {
        let graph = make_test_graph();
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();

        let stmt = parse("MATCH (n:Function) WHERE n.name = 'handleLogin' RETURN n").unwrap();
        let results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        assert_eq!(results.len(), 1);
        let row = &results[0];
        assert_eq!(row["n"]["name"], "handleLogin");
    }

    #[test]
    fn test_execute_where_contains() {
        let graph = make_test_graph();
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();

        let stmt = parse("MATCH (n:Function) WHERE n.name CONTAINS 'handle' RETURN n").unwrap();
        let results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["n"]["name"], "handleLogin");
    }

    #[test]
    fn test_execute_relationship_traversal() {
        let graph = make_test_graph();
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();

        let stmt =
            parse("MATCH (n)-[:CALLS]->(m) WHERE n.name = 'handleLogin' RETURN m.name").unwrap();
        let results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        assert_eq!(results.len(), 2);
        let names: Vec<&str> = results
            .iter()
            .filter_map(|r| r["m.name"].as_str())
            .collect();
        assert!(names.contains(&"validateToken"));
        assert!(names.contains(&"getUser"));
    }

    #[test]
    fn test_execute_count() {
        let graph = make_test_graph();
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();

        let stmt = parse("MATCH (n:Function) RETURN count(n)").unwrap();
        let results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["count"], 3);
    }

    #[test]
    fn test_execute_limit() {
        let graph = make_test_graph();
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();

        let stmt = parse("MATCH (n:Function) RETURN n LIMIT 2").unwrap();
        let results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        assert_eq!(results.len(), 2);
    }

    #[test]
    fn test_execute_order_by() {
        let graph = make_test_graph();
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();

        let stmt = parse("MATCH (n:Function) RETURN n.name ORDER BY n.name ASC").unwrap();
        let results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        let names: Vec<&str> = results
            .iter()
            .filter_map(|r| r["n.name"].as_str())
            .collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
    }

    #[test]
    fn test_execute_fts_call() {
        let graph = make_test_graph();
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::build(&graph);

        let stmt = parse("CALL QUERY_FTS_INDEX('fts_Function', 'handleLogin')").unwrap();
        let results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        assert!(!results.is_empty());
        assert_eq!(results[0]["name"], "handleLogin");
    }

    #[test]
    fn test_parse_and_where() {
        let stmt = parse(
            "MATCH (n:Function) WHERE n.name = 'handleLogin' AND n.filePath = 'src/auth.ts' RETURN n",
        ).unwrap();
        match stmt {
            CypherStatement::Match(mq) => match mq.where_clause.unwrap() {
                WhereExpr::And(left, right) => {
                    match *left {
                        WhereExpr::Eq(ref var, ref field, _) => {
                            assert_eq!(var, "n");
                            assert_eq!(field, "name");
                        }
                        _ => panic!("Expected Eq in left"),
                    }
                    match *right {
                        WhereExpr::Eq(ref var, ref field, _) => {
                            assert_eq!(var, "n");
                            assert_eq!(field, "filePath");
                        }
                        _ => panic!("Expected Eq in right"),
                    }
                }
                _ => panic!("Expected And"),
            },
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_execute_incoming_relationship() {
        let graph = make_test_graph();
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();

        let stmt =
            parse("MATCH (n)<-[:CALLS]-(m) WHERE n.name = 'validateToken' RETURN m.name").unwrap();
        let results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["m.name"], "handleLogin");
    }

    #[test]
    fn test_parse_or_where() {
        let stmt = parse(
            "MATCH (n:Function) WHERE n.name = 'handleLogin' OR n.name = 'validateToken' RETURN n",
        )
        .unwrap();
        match stmt {
            CypherStatement::Match(mq) => match mq.where_clause.unwrap() {
                WhereExpr::Or(left, right) => {
                    match *left {
                        WhereExpr::Eq(ref var, ref field, _) => {
                            assert_eq!(var, "n");
                            assert_eq!(field, "name");
                        }
                        _ => panic!("Expected Eq in left"),
                    }
                    match *right {
                        WhereExpr::Eq(ref var, ref field, _) => {
                            assert_eq!(var, "n");
                            assert_eq!(field, "name");
                        }
                        _ => panic!("Expected Eq in right"),
                    }
                }
                _ => panic!("Expected Or"),
            },
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_execute_or_where() {
        let graph = make_test_graph();
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();

        let stmt = parse(
            "MATCH (n:Function) WHERE n.name = 'handleLogin' OR n.name = 'validateToken' RETURN n.name",
        ).unwrap();
        let results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        assert_eq!(results.len(), 2);
        let names: Vec<&str> = results
            .iter()
            .filter_map(|r| r.get("n.name").and_then(|v| v.as_str()))
            .collect();
        assert!(names.contains(&"handleLogin"));
        assert!(names.contains(&"validateToken"));
    }

    #[test]
    fn where_parentheses_group_boolean_expressions() {
        let mut graph = KnowledgeGraph::new();
        for name in ["a", "b", "c"] {
            graph.add_node(GraphNode {
                id: format!("Function:exemple.py:{name}"),
                label: NodeLabel::Function,
                properties: NodeProperties {
                    name: name.into(),
                    file_path: "exemple.py".into(),
                    ..Default::default()
                },
            });
        }
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();
        for (predicate, expected) in [
            ("(n.name = 'a' OR n.name = 'b')", &["a", "b"][..]),
            ("n.name = 'a' OR n.name = 'b'", &["a", "b"][..]),
            (
                "(n.name = 'a' OR n.name = 'b') AND n.name <> 'b'",
                &["a"][..],
            ),
            ("NOT (n.name = 'a' OR (n.name = 'b'))", &["c"][..]),
        ] {
            let query =
                format!("MATCH (n:Function) WHERE {predicate} RETURN n.name ORDER BY n.name");
            let statement = parse(&query).expect("WHERE must accept grouped boolean expressions");
            let rows = execute(&statement, &graph, &indexes, &fts).unwrap();
            let names: Vec<_> = rows
                .iter()
                .map(|row| row["n.name"].as_str().unwrap())
                .collect();
            assert_eq!(names, expected, "{predicate}");
        }
    }

    #[test]
    fn test_and_has_higher_precedence_than_or() {
        // "a AND b OR c" should parse as "(a AND b) OR c"
        let stmt = parse(
            "MATCH (n:Function) WHERE n.name = 'handleLogin' AND n.filePath = 'src/auth.ts' OR n.name = 'validateToken' RETURN n",
        ).unwrap();
        match stmt {
            CypherStatement::Match(mq) => {
                match mq.where_clause.unwrap() {
                    WhereExpr::Or(left, _right) => {
                        // Left should be AND
                        matches!(*left, WhereExpr::And(_, _));
                    }
                    _ => panic!("Expected Or at top level"),
                }
            }
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_parse_not_equal() {
        let stmt = parse("MATCH (n:Function) WHERE n.name <> 'handleLogin' RETURN n").unwrap();
        match stmt {
            CypherStatement::Match(mq) => match mq.where_clause.unwrap() {
                WhereExpr::NotEq(var, field, CypherValue::Str(val)) => {
                    assert_eq!(var, "n");
                    assert_eq!(field, "name");
                    assert_eq!(val, "handleLogin");
                }
                _ => panic!("Expected NotEq"),
            },
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_parse_not_equal_bang() {
        let stmt = parse("MATCH (n:Function) WHERE n.name != 'handleLogin' RETURN n").unwrap();
        match stmt {
            CypherStatement::Match(mq) => {
                matches!(mq.where_clause.unwrap(), WhereExpr::NotEq(_, _, _));
            }
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_execute_not_equal() {
        let graph = make_test_graph();
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();

        let stmt = parse("MATCH (n:Function) WHERE n.name <> 'handleLogin' RETURN n.name").unwrap();
        let results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        // Should get all functions except handleLogin
        assert!(!results.is_empty());
        for r in &results {
            assert_ne!(r["n.name"], "handleLogin");
        }
    }

    #[test]
    fn test_parse_starts_with() {
        let stmt = parse("MATCH (n:Function) WHERE n.name STARTS WITH 'handle' RETURN n").unwrap();
        match stmt {
            CypherStatement::Match(mq) => match mq.where_clause.unwrap() {
                WhereExpr::StartsWith(var, field, text) => {
                    assert_eq!(var, "n");
                    assert_eq!(field, "name");
                    assert_eq!(text, "handle");
                }
                _ => panic!("Expected StartsWith"),
            },
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_execute_starts_with() {
        let graph = make_test_graph();
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();

        let stmt =
            parse("MATCH (n:Function) WHERE n.name STARTS WITH 'handle' RETURN n.name").unwrap();
        let results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["n.name"], "handleLogin");
    }

    #[test]
    fn test_parse_ends_with() {
        let stmt = parse("MATCH (n:Function) WHERE n.name ENDS WITH 'Token' RETURN n").unwrap();
        match stmt {
            CypherStatement::Match(mq) => match mq.where_clause.unwrap() {
                WhereExpr::EndsWith(var, field, text) => {
                    assert_eq!(var, "n");
                    assert_eq!(field, "name");
                    assert_eq!(text, "Token");
                }
                _ => panic!("Expected EndsWith"),
            },
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_execute_ends_with() {
        let graph = make_test_graph();
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();

        let stmt =
            parse("MATCH (n:Function) WHERE n.name ENDS WITH 'Token' RETURN n.name").unwrap();
        let results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        assert_eq!(results.len(), 1);
        assert_eq!(results[0]["n.name"], "validateToken");
    }

    #[test]
    fn test_parse_not_where() {
        let stmt = parse("MATCH (n:Function) WHERE NOT n.name = 'handleLogin' RETURN n").unwrap();
        match stmt {
            CypherStatement::Match(mq) => match mq.where_clause.unwrap() {
                WhereExpr::Not(inner) => {
                    matches!(*inner, WhereExpr::Eq(_, _, _));
                }
                _ => panic!("Expected Not"),
            },
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_execute_not_where() {
        let graph = make_test_graph();
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();

        let stmt =
            parse("MATCH (n:Function) WHERE NOT n.name = 'handleLogin' RETURN n.name").unwrap();
        let results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        assert!(!results.is_empty());
        for r in &results {
            assert_ne!(r["n.name"], "handleLogin");
        }
    }

    #[test]
    fn test_parse_distinct() {
        let stmt = parse("MATCH (n:Function) RETURN DISTINCT n.name").unwrap();
        match stmt {
            CypherStatement::Match(mq) => {
                assert!(mq.return_clause.distinct);
                assert_eq!(mq.return_clause.items.len(), 1);
            }
            _ => panic!("Expected Match"),
        }
    }

    #[test]
    fn test_execute_distinct() {
        let graph = make_test_graph();
        let indexes = GraphIndexes::build(&graph);
        let fts = super::super::fts::FtsIndex::new();

        // Without DISTINCT - get all functions
        let stmt = parse("MATCH (n:Function) RETURN n.name").unwrap();
        let all_results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        // With DISTINCT - should deduplicate
        let stmt = parse("MATCH (n:Function) RETURN DISTINCT n.name").unwrap();
        let distinct_results = execute(&stmt, &graph, &indexes, &fts).unwrap();

        // In this test graph, names are already unique, so counts should match
        assert_eq!(all_results.len(), distinct_results.len());
    }
    #[test]
    fn test_ordered_comparisons_numbers_and_strings() {
        let g = make_test_graph();
        for (op, expected) in [("<", 1), (">", 2), ("<=", 2), (">=", 3), ("<>", 3)] {
            let q = format!("MATCH (n) WHERE n.startLine {op} 10 RETURN n.name");
            let stmt = parse(&q).unwrap_or_else(|e| panic!("{q}: {e}"));
            assert_eq!(
                execute(
                    &stmt,
                    &g,
                    &GraphIndexes::build(&g),
                    &super::super::fts::FtsIndex::new()
                )
                .unwrap()
                .len(),
                expected,
                "{q}"
            );
        }
        for (op, expected) in [("<", 2), (">", 1), ("<=", 3), (">=", 2), ("<>", 3)] {
            let q = format!("MATCH (n) WHERE n.name {op} 'handleLogin' RETURN n.name");
            assert_eq!(
                execute(
                    &parse(&q).unwrap(),
                    &g,
                    &GraphIndexes::build(&g),
                    &super::super::fts::FtsIndex::new()
                )
                .unwrap()
                .len(),
                expected,
                "{q}"
            );
        }
    }
    #[test]
    fn test_ordered_line_span_and_incoming_arrow() {
        let g = make_test_graph();
        let q = "MATCH (m) WHERE m.filePath ENDS WITH 'auth.ts' AND m.startLine <= 35 AND m.endLine >= 35 RETURN m.name";
        assert_eq!(
            execute(
                &parse(q).unwrap(),
                &g,
                &GraphIndexes::build(&g),
                &super::super::fts::FtsIndex::new()
            )
            .unwrap()
            .len(),
            1
        );
        let q = "MATCH (m)<-[:CALLS]-(a) WHERE m.startLine >= 35 RETURN a.name";
        assert_eq!(
            execute(
                &parse(q).unwrap(),
                &g,
                &GraphIndexes::build(&g),
                &super::super::fts::FtsIndex::new()
            )
            .unwrap()
            .len(),
            2
        );
    }

    #[test]
    fn test_ordered_comparisons_missing_mixed_float_and_negative() {
        let mut g = make_test_graph();
        g.add_node(GraphNode {
            id: "missing".into(),
            label: NodeLabel::Method,
            properties: NodeProperties {
                name: "missing".into(),
                ..Default::default()
            },
        });
        let indexes = GraphIndexes::build(&g);
        let fts = super::super::fts::FtsIndex::new();
        for (condition, expected) in [
            ("n.startLine > 9.5", 3),
            ("n.startLine < -1", 0),
            ("n.startLine >= -0.5", 4),
            ("n.startLine < '100'", 0),
            ("n.name > 0", 0),
            ("n.isExported > true", 0),
            ("n.startLine <> 10", 3),
            ("n.start_line >= 35", 2),
            (
                "n.startLine < 10 OR n.startLine >= 35 AND NOT n.name = 'getUser'",
                2,
            ),
        ] {
            let q = format!("MATCH (n) WHERE {condition} RETURN n.name");
            assert_eq!(
                execute(&parse(&q).unwrap(), &g, &indexes, &fts)
                    .unwrap()
                    .len(),
                expected,
                "{q}"
            );
        }
    }
    #[test]
    fn ordered_query_rejects_unparsed_suffix() {
        for suffix in ["LIMIT 3.5", "LIMIT 3 RETURN n", "UNSUPPORTED n"] {
            let q = format!("MATCH (n:Method) WHERE n.startLine > 20 RETURN n.name {suffix}");
            assert!(parse(&q).is_err(), "silently accepted: {q}");
        }
    }

    #[test]
    fn test_integer_boundaries_are_not_silently_dropped() {
        let g = make_test_graph();
        let indexes = GraphIndexes::build(&g);
        let fts = super::super::fts::FtsIndex::new();
        for condition in [
            "n.startLine > -9223372036854775808",
            "n.startLine < 9223372036854775807",
        ] {
            let q = format!("MATCH (n) WHERE {condition} RETURN n.name");
            assert_eq!(
                execute(&parse(&q).unwrap(), &g, &indexes, &fts)
                    .unwrap()
                    .len(),
                4
            );
        }
        for literal in ["9223372036854775808", "-9223372036854775809"] {
            let error = parse(&format!(
                "MATCH (n) WHERE n.startLine < {literal} RETURN n.name"
            ))
            .unwrap_err()
            .to_string();
            assert!(
                error.contains(literal),
                "integer overflow must name the offending literal: {error}"
            );
            assert!(error.contains("Invalid numeric literal"), "{error}");
        }
    }
}
