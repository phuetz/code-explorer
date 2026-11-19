//! Query utilities for Cypher string handling and result formatting.

use serde_json::Value;

/// Escape a string for safe embedding in a Cypher query.
///
/// Prevents Cypher injection by escaping single quotes, double quotes,
/// backslashes, and newlines.
pub fn escape_cypher_string(s: &str) -> String {
    let mut escaped = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '\'' => escaped.push_str("\\'"),
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            '\0' => {} // strip null bytes
            _ => escaped.push(ch),
        }
    }
    escaped
}

/// Strip single-line (`//`) and block (`/* */`) comments from a Cypher query.
///
/// String literals are tracked so that `//` or `/* */` appearing INSIDE a
/// quoted string are NOT mistaken for comment markers. Without this, a query
/// like `MATCH (n) WHERE n.text = "// CREATE foo" CREATE (m)...` would have
/// the in-string `//` strip everything to end-of-line including the real
/// `CREATE` that follows, bypassing `is_write_query`'s safety check.
fn strip_cypher_comments(query: &str) -> String {
    let mut result = String::with_capacity(query.len());
    let chars: Vec<char> = query.chars().collect();
    let mut i = 0;
    let mut in_string: Option<char> = None; // active string quote, if any
    while i < chars.len() {
        let c = chars[i];
        if let Some(quote) = in_string {
            // Inside a string literal: emit verbatim. Honor `\X` escape
            // sequences so a `\"` inside a double-quoted string is not
            // mis-interpreted as the closing quote, and likewise for `\'`.
            if c == '\\' && i + 1 < chars.len() {
                result.push(c);
                result.push(chars[i + 1]);
                i += 2;
                continue;
            }
            result.push(c);
            if c == quote {
                in_string = None;
            }
            i += 1;
        } else if c == '\'' || c == '"' {
            // Enter string literal — emit the opening quote.
            in_string = Some(c);
            result.push(c);
            i += 1;
        } else if i + 1 < chars.len() && c == '/' && chars[i + 1] == '/' {
            // Skip line comment
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if i + 1 < chars.len() && c == '/' && chars[i + 1] == '*' {
            // Skip block comment
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i += 2; // skip */
        } else {
            result.push(c);
            i += 1;
        }
    }
    result
}

/// Check if a Cypher query is a write/mutation query.
///
/// Returns `true` if the query contains any write operations:
/// CREATE, DELETE, SET, MERGE, DROP, REMOVE, DETACH, ALTER — and the statements
/// that touch files or extensions on the database host: COPY, LOAD, EXPORT,
/// IMPORT, ATTACH, INSTALL (e.g. `LOAD FROM '/etc/passwd'`,
/// `COPY User FROM '<path>'`).
/// Uses case-insensitive word-boundary matching; string literals are blanked
/// first (their contents are data, e.g. a full-text search term).
/// Comments are stripped before checking to prevent bypass via comment injection.
pub fn is_write_query(query: &str) -> bool {
    let cleaned = strip_cypher_comments(query);
    contains_write_keyword(&blank_string_literals(&cleaned))
        || cypher_code_skeleton(query).is_none_or(|code| has_unapproved_call(&code, false))
}

/// Allow-list counterpart of [`is_write_query`]: `true` only for statements that
/// can be shown to be read-only. Anything the scanner cannot fully account for
/// is refused — an unterminated comment, string or quoted identifier (the rest
/// of the text would be hidden from the checks), invisible or control
/// characters in the code (`\u{200b}LOAD`, a BOM...), a statement that does not
/// start with a read keyword, or any write / file keyword.
///
/// This is the guard every backend sits behind (`DbAdapter::execute_query`);
/// [`is_write_query`] rejects all public CALL statements; the internal adapter
/// alone keeps the explicitly read-only QUERY_FTS_INDEX procedure.
pub fn is_read_only_query(query: &str) -> bool {
    let Some(skeleton) = cypher_code_skeleton(query) else {
        return false;
    };
    if contains_write_keyword(&skeleton) || has_unapproved_call(&skeleton, true) {
        return false;
    }
    let mut statements = 0;
    for statement in skeleton.split(';') {
        let first = statement
            .split_whitespace()
            .next()
            .map(str::to_ascii_uppercase);
        match first.as_deref() {
            None => continue, // empty segment (trailing ';')
            Some(
                "MATCH" | "OPTIONAL" | "WITH" | "RETURN" | "UNWIND" | "CALL" | "EXPLAIN"
                | "PROFILE",
            ) => statements += 1,
            Some(_) => return false,
        }
    }
    statements > 0
}

/// Only the full-text query procedure is part of the public read API. A
/// backend extension must not silently grant filesystem access through CALL.
fn has_unapproved_call(code: &str, allow_internal_fts: bool) -> bool {
    let upper = code.to_ascii_uppercase();
    for (start, _) in upper.match_indices("CALL") {
        let end = start + 4;
        let word = |c: char| c.is_alphanumeric() || c == '_';
        if code[..start].chars().next_back().is_some_and(word)
            || code[end..].chars().next().is_some_and(word)
        {
            continue;
        }
        let rest = code[end..].trim_start();
        let name_end = rest.find(|c: char| !word(c)).unwrap_or(rest.len());
        // A property/label may be named `call`, but must not conceal a
        // procedure name or a call expression after it (including comments).
        if matches!(
            code[..start].trim_end().chars().next_back(),
            Some('.' | ':')
        ) && name_end == 0
            && !rest.starts_with('(')
        {
            continue;
        }
        if !allow_internal_fts
            || !rest[..name_end].eq_ignore_ascii_case("QUERY_FTS_INDEX")
            || !rest[name_end..].trim_start().starts_with('(')
        {
            return true;
        }
    }
    false
}

/// The query with comments, string literals and quoted identifiers replaced by
/// spaces, or `None` when it cannot be read unambiguously (see
/// [`is_read_only_query`]).
fn cypher_code_skeleton(query: &str) -> Option<String> {
    fn invisible(c: char) -> bool {
        (c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
            || matches!(c, '\u{00ad}' | '\u{180e}' | '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
    }
    let chars: Vec<char> = query.chars().collect();
    let mut out = String::with_capacity(query.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '/' if chars.get(i + 1) == Some(&'/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                out.push(' ');
            }
            '/' if chars.get(i + 1) == Some(&'*') => {
                i += 2;
                loop {
                    match (chars.get(i), chars.get(i + 1)) {
                        (Some('*'), Some('/')) => {
                            i += 2;
                            break;
                        }
                        (Some(_), _) => i += 1,
                        (None, _) => return None, // unterminated comment
                    }
                }
                out.push(' ');
            }
            '\'' | '"' | '`' => {
                i += 1;
                loop {
                    match chars.get(i) {
                        Some('\\') if c != '`' => i += 2,
                        Some(&q) if q == c => {
                            i += 1;
                            break;
                        }
                        Some(_) => i += 1,
                        None => return None, // unterminated literal / identifier
                    }
                }
                out.push(' ');
            }
            c if invisible(c) => return None,
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    Some(out)
}

/// Whether `code` (comments and literals already blanked) contains a write or
/// file keyword as a whole word, after any Unicode whitespace.
fn contains_write_keyword(code: &str) -> bool {
    let upper = code.to_uppercase();
    let write_patterns = [
        "CREATE", "DELETE", "SET", "MERGE", "DROP", "REMOVE", "DETACH", "ALTER", "COPY", "LOAD",
        "EXPORT", "IMPORT", "ATTACH", "INSTALL",
    ];
    for pattern in &write_patterns {
        let mut search_start = 0;
        while let Some(offset) = upper[search_start..].find(pattern) {
            let pos = search_start + offset;
            search_start = pos + 1;
            let end_pos = pos + pattern.len();
            let left_ok = upper[..pos]
                .chars()
                .next_back()
                .is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '{' | ';'));
            if !left_ok {
                continue;
            }
            let right_ok = upper[end_pos..]
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || matches!(c, '(' | ')' | '{' | '}' | ';'));
            if right_ok {
                return true;
            }
        }
    }
    false
}

/// Replace the contents of quoted string literals with spaces so that words in
/// *data* (`'load balancer'`, a full-text search term) are not read as
/// statements. Backslash escapes are honoured. An unterminated literal is left
/// as code, which errs on the side of refusing.
fn blank_string_literals(query: &str) -> String {
    let chars: Vec<char> = query.chars().collect();
    let mut out = String::with_capacity(query.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c != '\'' && c != '"' {
            out.push(c);
            i += 1;
            continue;
        }
        let mut j = i + 1;
        let mut closed = false;
        while j < chars.len() {
            match chars[j] {
                '\\' => j += 2,
                q if q == c => {
                    closed = true;
                    break;
                }
                _ => j += 1,
            }
        }
        if closed {
            out.push(c);
            out.extend(std::iter::repeat_n(' ', j - i - 1));
            out.push(c);
            i = j + 1;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// Format query result rows as a JSON array string.
pub fn format_query_result(rows: &[Value]) -> String {
    let arr = Value::Array(rows.to_vec());
    serde_json::to_string_pretty(&arr).unwrap_or_else(|_| "[]".to_string())
}

/// Format query result rows as a compact JSON array string.
pub fn format_query_result_compact(rows: &[Value]) -> String {
    let arr = Value::Array(rows.to_vec());
    serde_json::to_string(&arr).unwrap_or_else(|_| "[]".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_escape_cypher_string() {
        assert_eq!(escape_cypher_string("hello"), "hello");
        assert_eq!(escape_cypher_string("it's"), "it\\'s");
        assert_eq!(escape_cypher_string("line\nbreak"), "line\\nbreak");
        assert_eq!(escape_cypher_string(r#"say "hi""#), r#"say \"hi\""#);
        assert_eq!(escape_cypher_string("back\\slash"), "back\\\\slash");
        assert_eq!(escape_cypher_string("null\x00byte"), "nullbyte");
    }

    #[test]
    fn test_is_write_query() {
        // Write queries
        assert!(is_write_query("CREATE (n:File {id: '1'})"));
        assert!(is_write_query("MATCH (n) DELETE n"));
        assert!(is_write_query("MATCH (n) SET n.name = 'x'"));
        assert!(is_write_query("MERGE (n:File {id: '1'})"));
        assert!(is_write_query("DROP TABLE File"));
        assert!(is_write_query("MATCH (n) REMOVE n.name"));
        assert!(is_write_query("MATCH (n) DETACH DELETE n"));

        // Read queries
        assert!(!is_write_query("MATCH (n:File) RETURN n"));
        assert!(!is_write_query("MATCH (n)-[r]->(m) RETURN n, r, m"));
        assert!(!is_write_query(
            "MATCH (n:File) WHERE n.name = 'test' RETURN n"
        ));
    }

    /// I7 (audit Grok 2026-10-08): statements that read or write server-side
    /// files (`COPY`, `LOAD FROM`, `EXPORT/IMPORT DATABASE`, `ATTACH`,
    /// `INSTALL`) are not read-only queries even though they have no CREATE/SET.
    #[test]
    fn test_is_write_query_flags_file_and_extension_statements() {
        for query in [
            "LOAD FROM '/etc/passwd' RETURN *",
            "COPY Secret TO '/tmp/out.csv'",
            "COPY User FROM '/home/user/.codeexplorer/chat-config.json'",
            "copy User from '/tmp/x.csv'",
            "MATCH (n) RETURN n; COPY (MATCH (a) RETURN a) TO '/tmp/o.csv'",
            "EXPORT DATABASE '/tmp/dump'",
            "IMPORT DATABASE '/tmp/dump'",
            "ATTACH '/tmp/other.db' AS other (dbtype kuzu)",
            "INSTALL json",
            "LOAD EXTENSION json",
        ] {
            assert!(is_write_query(query), "doit être refusé: {query}");
        }
    }

    #[test]
    fn test_is_write_query_keeps_accepting_plain_reads_with_similar_words() {
        for query in [
            "MATCH (n:Import) RETURN n",
            "MATCH (n:File) WHERE n.name = 'copy' RETURN n",
            "MATCH (n) WHERE n.name CONTAINS 'load' RETURN n.name",
            "MATCH (n:Function {name: 'Download'}) RETURN n",
            "MATCH (c:Class) RETURN c.copyright, c.payload, c.exported",
        ] {
            assert!(!is_write_query(query), "faux positif: {query}");
        }
    }

    /// Review 2026-10-08: the word boundary only knew a handful of ASCII
    /// separators, so `LOAD` after a CR, VT or a Unicode space was not seen.
    #[test]
    fn test_is_write_query_sees_keywords_after_any_whitespace() {
        for sep in ["\r", "\u{0b}", "\u{0c}", "\u{a0}", "\u{2003}", "\u{3000}"] {
            for stmt in [
                "LOAD FROM 'x' RETURN *",
                "COPY U TO 'x'",
                "DELETE n",
                "SET n.a = 1",
            ] {
                let q = format!("MATCH (n){sep}{stmt}");
                assert!(is_write_query(&q), "{q:?}");
                let q = format!("MATCH (n) RETURN n;{sep}{stmt}");
                assert!(is_write_query(&q), "{q:?}");
            }
        }
        assert!(is_write_query("LOAD\rFROM 'x' RETURN *"));
        assert!(is_write_query("MATCH (n)\nDELETE\u{a0}n"));
    }

    /// Words inside a string literal are data, not statements: the full-text
    /// search interpolates what the user typed ("import", "load balancer"...).
    #[test]
    fn test_is_write_query_ignores_string_literal_contents_but_not_what_follows() {
        for q in [
            "MATCH (n) WHERE n.name = 'set up' RETURN n",
            "MATCH (n) WHERE n.name = \"delete me\" RETURN n",
            "MATCH (n) WHERE n.name = 'it\\'s a drop in the bucket' RETURN n",
        ] {
            assert!(!is_write_query(q), "faux positif: {q}");
        }
        for q in [
            "CALL QUERY_FTS_INDEX('fts_Function', 'copy import export')",
            "CALL QUERY_FTS_INDEX('fts_Function', 'load balancer install')",
            "MATCH (n) WHERE n.name = 'x' DELETE n",
            "MATCH (n) WHERE n.name = 'it\\'s' DETACH DELETE n",
            "MATCH (n) WHERE n.name = 'a' RETURN n; LOAD FROM 'f' RETURN *",
            "MATCH (n) WHERE n.name = 'unterminated DELETE n",
        ] {
            assert!(is_write_query(q), "à refuser: {q}");
        }
    }

    #[test]
    fn test_is_write_query_case_insensitive() {
        assert!(is_write_query("create (n:File {id: '1'})"));
        assert!(is_write_query("match (n) delete n"));
    }

    #[test]
    fn test_is_write_query_string_literal_comment_bypass() {
        // Regression: a `//` inside a string literal must NOT be treated as
        // a line comment, otherwise stripping it would also discard a real
        // CREATE / DELETE / SET that follows on the same line and bypass
        // the write check entirely.
        assert!(is_write_query(
            "MATCH (n) WHERE n.text = \"// foo\" CREATE (m:File {id: 'x'}) RETURN m"
        ));
        assert!(is_write_query(
            "MATCH (n) WHERE n.text = '/* x */' DELETE n"
        ));
        // Comments OUTSIDE strings still get stripped, so a write keyword
        // hidden in a real comment is not flagged.
        assert!(!is_write_query("// CREATE (n:File)\nMATCH (n) RETURN n"));
    }

    #[test]
    fn test_format_query_result() {
        let rows = vec![
            json!({"name": "main", "type": "Function"}),
            json!({"name": "User", "type": "Class"}),
        ];
        let formatted = format_query_result(&rows);
        assert!(formatted.contains("main"));
        assert!(formatted.contains("User"));

        let compact = format_query_result_compact(&rows);
        assert!(!compact.contains('\n'));
    }

    #[test]
    fn test_format_empty_result() {
        let rows: Vec<Value> = vec![];
        assert_eq!(format_query_result(&rows), "[]");
    }

    // --- Reprise 2: refuse by default (allow-list), not variant by variant ------

    #[test]
    fn read_only_accepts_the_statements_the_engine_serves() {
        for q in [
            "MATCH (n:Function) RETURN n LIMIT 5",
            "  match (n) where n.name = 'load' return n",
            "OPTIONAL MATCH (n)-[r]->(m) RETURN n, r, m",
            "CALL QUERY_FTS_INDEX('fts_Function', 'load balancer copy import')",
            "WITH 1 AS x RETURN x",
            "UNWIND [1,2] AS x RETURN x",
            "EXPLAIN MATCH (n) RETURN n",
            "MATCH (n) RETURN n; MATCH (m) RETURN m",
            "// commentaire\nMATCH (n) RETURN n /* fin */",
            "MATCH (n:`Weird Label`) RETURN n",
        ] {
            assert!(is_read_only_query(q), "refusé à tort: {q:?}");
        }
    }

    #[test]
    fn read_only_refuses_everything_it_cannot_prove_harmless() {
        for q in [
            "",
            "   ",
            "LOAD FROM '/etc/passwd' RETURN *",
            "COPY Secret TO '/tmp/out.csv'",
            "MATCH (n) DETACH DELETE n",
            "MATCH (n) RETURN n; LOAD FROM 'x' RETURN *",
            // invisible characters glued to a keyword or a statement start
            "\u{200b}LOAD FROM 'x' RETURN *",
            "\u{feff}MATCH (n) RETURN n",
            "MATCH (n)\u{200b}LOAD FROM 'x' RETURN *",
            "MATCH (n) RETURN n;\u{2060}COPY U TO 'x'",
            "MATCH (n)\u{0}DELETE n",
            // unterminated block comment / string / identifier hide the rest
            "MATCH (n) RETURN n /* LOAD FROM 'x'",
            "MATCH (n) WHERE n.name = 'oops RETURN n",
            "MATCH (n:`oops) RETURN n",
            // not a read statement at all
            "RETURN 1; USE other",
            "FOO BAR",
            "INSTALL json",
        ] {
            assert!(!is_read_only_query(q), "accepté à tort: {q:?}");
        }
    }
}

#[cfg(test)]
mod review_procedures {
    use super::*;
    #[test]
    fn read_only_refuses_unknown_procedures_in_every_entrypoint() {
        for query in [
            "CALL file_scan('/etc/passwd')",
            "EXPLAIN CALL read_file('/etc/passwd')",
            "MATCH (n) CALL file_scan('/etc/passwd') RETURN n",
            "CALL `file_scan`('/etc/passwd')",
            "CALL QUERY_FTS_INDEX('x','y'); CALL file_scan('/tmp/x')",
            "MATCH (n) RETURN n .CALL file_scan('/etc/passwd')",
            "MATCH (n) RETURN n:CALL file_scan('/etc/passwd')",
            "MATCH (n) RETURN n .CALL /* hidden */ file_scan('/etc/passwd')",
        ] {
            assert!(!is_read_only_query(query), "allowed {query}");
            assert!(is_write_query(query), "CLI guard allowed {query}");
        }
        assert!(is_read_only_query(
            "CALL QUERY_FTS_INDEX('fts_Function', 'file_scan')"
        ));
        assert!(is_read_only_query("MATCH (n) WHERE n.call = 'x' RETURN n"));
        assert!(!is_write_query("MATCH (n) WHERE n.call = 'x' RETURN n"));
        assert!(is_read_only_query("MATCH (n:CALL) RETURN n.call"));
        assert!(is_write_query(
            "CALL QUERY_FTS_INDEX('fts_Function', 'file_scan')"
        ));
    }
}
