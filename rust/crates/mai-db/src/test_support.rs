//! Ganchos de falha só para testes de outros crates (feature `test-support`, ligada só em `dev-dependencies`).
//! O DDL fica aqui porque só o `mai-db` cria objetos no banco (guarda AC-8/NUC-4 em mai-runtime/tests/a0_catalog.rs).

use mai_core::ports::PortError;
use rusqlite::Connection;

/// Liga (`true`) ou desliga a falha de toda gravação de `edition.cover_path`.
pub fn fail_cover_path_updates(conn: &Connection, on: bool) -> Result<(), PortError> {
    let sql = if on {
        "CREATE TRIGGER test_falha_capa BEFORE UPDATE OF cover_path ON edition
         BEGIN SELECT RAISE(ABORT, 'falha de teste'); END;"
    } else {
        "DROP TRIGGER IF EXISTS test_falha_capa;"
    };
    conn.execute_batch(sql).map_err(|e| PortError::Storage(e.to_string()))
}

/// Provoca falha no COMMIT após uma inserção de arquivo, para testar a limpeza da cópia.
pub fn fail_pdf_commit(conn: &Connection) -> Result<(), PortError> {
    conn.execute_batch(
        "CREATE TABLE reject_pdf (fk INTEGER REFERENCES edition(id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TRIGGER reject_insert AFTER INSERT ON file BEGIN INSERT INTO reject_pdf VALUES(-42); END;",
    ).map_err(|e| PortError::Storage(e.to_string()))
}
