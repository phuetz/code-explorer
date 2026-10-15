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
    assert!(!is_write_query("MATCH (n) WHERE n.name = 'DELETE' RETURN n"));
}
