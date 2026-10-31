use code_explorer_db::query::is_write_query;

#[test]
fn argon_security_blocks_io_and_unknown_procedures_without_rejecting_literals() {
    for query in [
        "COPY (SELECT 1) TO '/tmp/x'",
        "ATTACH '/tmp/db'",
        "LOAD FROM '/etc/passwd' RETURN *",
        "CALL file_scan('/etc/passwd')",
    ] {
        assert!(is_write_query(query), "unsafe query accepted: {query}");
    }
    assert!(!is_write_query(
        "MATCH (n) WHERE n.name = 'DELETE' RETURN n"
    ));
}

#[test]
fn argon_public_query_guard_rejects_all_call_statements() {
    assert!(is_write_query(
        "CALL QUERY_FTS_INDEX('fts_Function', 'term')"
    ));
    assert!(is_write_query(
        "MATCH (n) CALL /* comment */ QUERY_FTS_INDEX('x', 'y') RETURN n"
    ));
    assert!(!is_write_query(
        "MATCH (n) WHERE n.name = 'CALL DELETE COPY' RETURN n"
    ));
    assert!(!is_write_query("MATCH (n:CALL) RETURN n.call"));
}
