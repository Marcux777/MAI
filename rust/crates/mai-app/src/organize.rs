//! Organizador pela tela (SPEC P2): planejar, aplicar e desfazer com as quatro funções de `mai-runtime`.
//! Este módulo não grava estado de manifesto por conta própria; só chama o backend, lê contagens e traduz códigos.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::Ordering;

use mai_core::ports::OrganizeStore;
use mai_db::organize::SqliteOrganizeStore;
use mai_runtime::error::RuntimeError;
use mai_runtime::organizer::{apply_manifest, boot_reconcile, preview_manifest, rollback_manifest};

use crate::{AppError, Library};

/// Quantas organizações a lista de Dados mostra.
pub const HISTORY_LIMIT: usize = 10;

/// Códigos de falha que o backend grava em `organize_op.error`. O que não estiver aqui vira `other`:
/// a tela nunca mostra texto vindo do banco.
const KNOWN_REASONS: &[&str] = &[
    "path_traversal_or_symlink",
    "untrusted_dir_permissions",
    "unexpected_concurrent_inode_change",
    "destination_already_exists",
    "source_not_found",
    "io_or_storage_error",
    "crash_conflict_both_present",
    "crash_conflict_dst_hash_mismatch",
    "src_and_dst_missing_after_crash",
    "occupant_restored_after_apply_failure",
    "rollback_path_traversal_or_symlink",
    "rollback_untrusted_dir_permissions",
    "rollback_unexpected_concurrent_inode_change",
    "rollback_destination_already_exists",
    "rollback_source_not_found",
    "rollback_io_or_storage_error",
    "rollback_dst_occupied_by_other_file",
    "rollback_src_occupied_by_other_file",
    "rollback_src_and_dst_missing",
    "rollback_restore_displaced_failed",
    "rollback_unsettled",
];

fn reason_code(raw: &str) -> &'static str {
    KNOWN_REASONS.iter().copied().find(|known| *known == raw).unwrap_or("other")
}

/// Fase de uma operação em andamento, para a barra de progresso.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrganizePhase {
    Apply,
    Undo,
}

/// Resultado de planejar a organização.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrganizeOutcome {
    /// O número planejado mudou desde a prévia; nada foi criado. A tela mostra o novo número e pede de novo.
    Changed { planned: usize },
    Planned { manifest_id: i64, planned: usize },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganizeReport {
    pub manifest_id: i64,
    pub moved: usize,
    pub skipped: usize,
    pub failed: usize,
    /// Código sanitizado de cada falha e quantas vezes ocorreu.
    pub reasons: Vec<(&'static str, usize)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoReport {
    pub manifest_id: i64,
    pub reverted: usize,
    pub failed: usize,
    pub reasons: Vec<(&'static str, usize)>,
}

/// Uma linha de "Organizações feitas".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrganizationRecord {
    pub manifest_id: i64,
    pub created_at: Option<String>,
    pub folder: String,
    pub moved: i64,
    pub failed: i64,
    /// Há algo a desfazer (ao menos uma operação concluída).
    pub undoable: bool,
}

fn organize_error(error: RuntimeError) -> AppError {
    AppError::Organize(error.sanitized_code())
}

fn tally<'a>(reasons: impl Iterator<Item = &'a str>) -> Vec<(&'static str, usize)> {
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
    for raw in reasons {
        *counts.entry(reason_code(raw)).or_default() += 1;
    }
    counts.into_iter().collect()
}

impl Library {
    /// Repara organizações interrompidas, sob a mesma trava da importação. Roda uma vez por acervo aberto; um
    /// erro deixa o organizador (e a importação) bloqueados e é tentado de novo na próxima chamada.
    /// Bloqueia: chamar fora da thread da interface.
    pub fn reconcile_on_open(&self) -> Result<(), AppError> {
        if self.reconciled.load(Ordering::Acquire) {
            return Ok(());
        }
        let _guard = self.op_lock.acquire_blocking();
        // Quem esperava a trava pode ter visto outro terminar o reparo.
        if self.reconciled.load(Ordering::Acquire) {
            return Ok(());
        }
        boot_reconcile(self.pool(), &self.roots, None).map_err(|e| AppError::Reconcile(e.sanitized_code()))?;
        self.reconciled.store(true, Ordering::Release);
        Ok(())
    }

    /// O organizador só é liberado depois do reparo.
    pub fn organizer_ready(&self) -> bool {
        self.reconciled.load(Ordering::Acquire)
    }

    fn ready(&self) -> Result<(), AppError> {
        if self.organizer_ready() { Ok(()) } else { Err(AppError::Reconcile("E_NOT_RECONCILED")) }
    }

    /// Últimas organizações `applied` ou `failed`, da mais nova à mais antiga.
    pub fn organization_history(&self) -> Result<Vec<OrganizationRecord>, AppError> {
        let rows = SqliteOrganizeStore::new(self.pool()).recent_manifests(&["applied", "failed"], HISTORY_LIMIT)?;
        Ok(rows
            .into_iter()
            .map(|row| OrganizationRecord {
                manifest_id: row.record.id,
                created_at: row.record.created_at,
                folder: row.record.root,
                moved: row.done,
                failed: row.failed,
                undoable: row.done > 0,
            })
            .collect())
    }

    /// Cria o manifesto (só ao confirmar). Se o número planejado já não é o da prévia, não cria nada.
    pub fn plan_organization(
        &self, destination: &Path, template: &str, expected: usize,
    ) -> Result<OrganizeOutcome, AppError> {
        self.ready()?;
        // Mesmas regras da prévia: pasta autorizada do acervo e padrão válido.
        let fresh = self.preview_organization(destination, template)?.planned;
        if fresh != expected || fresh == 0 {
            return Ok(OrganizeOutcome::Changed { planned: fresh });
        }
        let (manifest, _, summary) = preview_manifest(self.pool(), &self.roots, destination, Some(template.trim()), None)
            .map_err(organize_error)?;
        if summary.planned != expected {
            return Ok(OrganizeOutcome::Changed { planned: summary.planned });
        }
        Ok(OrganizeOutcome::Planned { manifest_id: manifest.id, planned: summary.planned })
    }

    /// Aplica o manifesto. Não há cancelamento: o backend não interrompe. Bloqueia; chamar fora da tela.
    pub fn apply_organization(&self, manifest_id: i64) -> Result<OrganizeReport, AppError> {
        self.ready()?;
        let summary = apply_manifest(self.pool(), &self.roots, &self.op_lock, None, manifest_id, None)
            .map_err(organize_error)?;
        let store = SqliteOrganizeStore::new(self.pool());
        let ops = store.get_manifest(manifest_id)?.map(|(_, ops)| ops).unwrap_or_default();
        let reasons = tally(ops.iter().filter(|op| op.status == "failed").filter_map(|op| op.error.as_deref()));
        Ok(OrganizeReport {
            manifest_id,
            moved: summary.done,
            skipped: summary.skipped,
            failed: summary.failed,
            reasons,
        })
    }

    /// Desfaz uma organização. Arquivo mudado ou removido depois não volta: vira falha no resultado.
    pub fn undo_organization(&self, manifest_id: i64) -> Result<UndoReport, AppError> {
        self.ready()?;
        let summary = rollback_manifest(self.pool(), &self.roots, &self.op_lock, None, manifest_id)
            .map_err(organize_error)?;
        let store = SqliteOrganizeStore::new(self.pool());
        let ops = store.get_manifest(manifest_id)?.map(|(_, ops)| ops).unwrap_or_default();
        let reasons = tally(
            ops.iter()
                .filter(|op| op.status == "failed")
                .filter_map(|op| op.error.as_deref())
                .filter(|error| error.starts_with("rollback_")),
        );
        Ok(UndoReport { manifest_id, reverted: summary.reverted, failed: summary.failed, reasons })
    }

    /// Operações ainda por fazer, lidas do banco (para "X de N": N é o valor lido antes de começar).
    pub fn pending_operations(&self, manifest_id: i64, phase: OrganizePhase) -> Result<i64, AppError> {
        let counts = SqliteOrganizeStore::new(self.pool()).op_status_counts(manifest_id)?;
        Ok(match phase {
            OrganizePhase::Apply => counts.planned + counts.moving,
            OrganizePhase::Undo => counts.done + counts.rolling_back,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AppDirs;
    use mai_core::ports::PortError;
    use rusqlite::params;
    use std::os::unix::fs::DirBuilderExt;
    use std::path::PathBuf;

    struct Fixture {
        _tmp: tempfile::TempDir,
        dirs: AppDirs,
        destination: PathBuf,
        library: Library,
    }

    /// Acervo de teste com uma pasta de organização e dois livros (Alfa e Beta) na pasta de importação.
    fn fixture() -> Fixture {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = root.join("home");
        std::fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let destination = home.join("organizados");
        std::fs::DirBuilder::new().mode(0o700).create(&destination).unwrap();
        let dirs = AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let mut config = library.config().clone();
        config.library_dirs.push(destination.clone());
        drop(library);
        let library = Library::open(&dirs, config).unwrap();
        library
            .pool()
            .write_immediate(|conn| {
                let sql = |e: rusqlite::Error| PortError::Storage(e.to_string());
                conn.execute_batch(
                    "INSERT INTO work(id,title) VALUES (1,'Alfa'),(2,'Beta');
                     INSERT INTO edition(id,work_id) VALUES (1,1),(2,2);",
                )
                .map_err(sql)?;
                for (id, name) in [(1, "alfa.pdf"), (2, "beta.pdf")] {
                    let path = library.config().uploads_dir.join(name);
                    std::fs::write(&path, format!("bytes de {name}")).unwrap();
                    conn.execute("INSERT INTO file(edition_id,path,ext) VALUES (?1,?2,'pdf')", params![id, path.to_string_lossy()])
                        .map_err(sql)?;
                }
                Ok(())
            })
            .unwrap();
        Fixture { _tmp: tmp, dirs, destination, library }
    }

    fn file_paths(library: &Library) -> Vec<String> {
        library
            .pool()
            .read(|conn| {
                let mut stmt = conn
                    .prepare("SELECT path FROM file ORDER BY edition_id")
                    .map_err(|e| PortError::Storage(e.to_string()))?;
                let rows = stmt
                    .query_map([], |r| r.get::<_, String>(0))
                    .and_then(|rows| rows.collect::<Result<Vec<_>, _>>())
                    .map_err(|e| PortError::Storage(e.to_string()))?;
                Ok(rows)
            })
            .unwrap()
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut found: Vec<String> =
            std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        found.sort();
        found
    }

    /// T4: queda no meio do aplicar (manifesto `applying`, operação `moving`, arquivo já no destino).
    /// Ao reabrir, o organizador só libera depois do reparo; nada se perde e o desfazer funciona.
    #[test]
    fn reopening_after_a_crash_repairs_before_the_organizer_unlocks_and_undo_still_works() {
        let fx = fixture();
        let alfa = fx.library.config().uploads_dir.join("alfa.pdf");
        let beta = fx.library.config().uploads_dir.join("beta.pdf");
        fx.library.reconcile_on_open().unwrap();
        let OrganizeOutcome::Planned { manifest_id, planned: 2 } =
            fx.library.plan_organization(&fx.destination, "{title}.{ext}", 2).unwrap()
        else {
            panic!("planejamento inesperado")
        };
        fx.library.apply_organization(manifest_id).unwrap();
        assert!(!alfa.exists() && fx.destination.join("Alfa.pdf").exists());

        // Estado de uma queda logo depois do rename e antes do commit no banco, para a operação do Alfa.
        fx.library
            .pool()
            .write_immediate(|conn| {
                let sql = |e: rusqlite::Error| PortError::Storage(e.to_string());
                conn.execute("UPDATE organize_manifest SET status='applying' WHERE id=?1", params![manifest_id]).map_err(sql)?;
                conn.execute("UPDATE organize_op SET status='moving', dst_sha256=NULL WHERE edition_id=1", []).map_err(sql)?;
                conn.execute("UPDATE file SET path=?1 WHERE edition_id=1", params![alfa.to_string_lossy()]).map_err(sql)?;
                Ok(())
            })
            .unwrap();
        let Fixture { dirs, library, destination, _tmp } = fx;
        let config = library.config().clone();
        drop(library);

        let library = Library::open(&dirs, config).unwrap();
        assert!(!library.organizer_ready());
        assert!(matches!(
            library.plan_organization(&destination, "{title}.{ext}", 0),
            Err(AppError::Reconcile(_))
        ));
        assert!(matches!(library.undo_organization(manifest_id), Err(AppError::Reconcile(_))));
        library.reconcile_on_open().unwrap();
        assert!(library.organizer_ready());

        let dst = |name: &str| destination.join(name).to_string_lossy().into_owned();
        assert_eq!(file_paths(&library), vec![dst("Alfa.pdf"), dst("Beta.pdf")]);
        assert_eq!(std::fs::read(destination.join("Alfa.pdf")).unwrap(), b"bytes de alfa.pdf");
        let history = library.organization_history().unwrap();
        assert_eq!((history.len(), history[0].moved, history[0].undoable), (1, 2, true));

        let undone = library.undo_organization(manifest_id).unwrap();
        assert_eq!((undone.reverted, undone.failed), (2, 0));
        assert_eq!(std::fs::read(&alfa).unwrap(), b"bytes de alfa.pdf");
        assert_eq!(std::fs::read(&beta).unwrap(), b"bytes de beta.pdf");
        assert!(names(&destination).is_empty());
        assert_eq!(
            file_paths(&library),
            vec![alfa.to_string_lossy().into_owned(), beta.to_string_lossy().into_owned()]
        );
    }

    /// T5: aplicar e desfazer com uma colisão (destino ocupado por arquivo de fora) e uma falha ao desfazer
    /// (arquivo removido depois de organizado). As contagens e os motivos batem; nada é sobrescrito.
    #[test]
    fn apply_then_undo_restores_bytes_paths_and_the_outside_file_and_reports_what_could_not_return() {
        let fx = fixture();
        let alfa = fx.library.config().uploads_dir.join("alfa.pdf");
        let beta = fx.library.config().uploads_dir.join("beta.pdf");
        let occupant = fx.destination.join("Alfa.pdf");
        std::fs::write(&occupant, b"arquivo de fora").unwrap();
        fx.library.reconcile_on_open().unwrap();

        // Número diferente do da prévia: nada é criado e a tela pede de novo.
        assert_eq!(
            fx.library.plan_organization(&fx.destination, "{title}.{ext}", 1).unwrap(),
            OrganizeOutcome::Changed { planned: 2 }
        );
        assert!(SqliteOrganizeStore::new(fx.library.pool()).list_manifests_by_status(&["preview"]).unwrap().is_empty());
        let OrganizeOutcome::Planned { manifest_id, planned } =
            fx.library.plan_organization(&fx.destination, "{title}.{ext}", 2).unwrap()
        else {
            panic!("planejamento inesperado")
        };
        assert_eq!(planned, 2);
        assert_eq!(fx.library.pending_operations(manifest_id, OrganizePhase::Apply).unwrap(), 2);

        let applied = fx.library.apply_organization(manifest_id).unwrap();
        assert_eq!((applied.moved, applied.failed, applied.skipped), (2, 0, 0));
        assert!(applied.reasons.is_empty());
        assert_eq!(fx.library.pending_operations(manifest_id, OrganizePhase::Apply).unwrap(), 0);
        assert_eq!(std::fs::read(&occupant).unwrap(), b"bytes de alfa.pdf");
        let found = names(&fx.destination);
        let keep = found.iter().find(|n| n.starts_with("Alfa.pdf.mai.keep.")).expect("o arquivo de fora foi guardado");
        assert_eq!(std::fs::read(fx.destination.join(keep)).unwrap(), b"arquivo de fora");
        assert!(!alfa.exists() && !beta.exists());

        // Beta some depois de organizado: não volta, e o aviso aparece no resultado.
        std::fs::remove_file(fx.destination.join("Beta.pdf")).unwrap();
        let undone = fx.library.undo_organization(manifest_id).unwrap();
        assert_eq!((undone.reverted, undone.failed), (1, 1));
        assert!(undone.reasons.iter().all(|(code, _)| *code != "other"), "{:?}", undone.reasons);
        assert_eq!(undone.reasons.iter().map(|(_, n)| n).sum::<usize>(), 1);
        assert_eq!(std::fs::read(&alfa).unwrap(), b"bytes de alfa.pdf");
        assert_eq!(std::fs::read(&occupant).unwrap(), b"arquivo de fora");
        assert!(!beta.exists());
        assert_eq!(names(&fx.destination), vec!["Alfa.pdf".to_string()]);
    }
}
