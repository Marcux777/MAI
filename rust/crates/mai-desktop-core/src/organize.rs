//! Textos do organizador na tela (SPEC P2), em português e inglês, sem GTK e sem banco.
//! Os motivos de falha chegam como código sanitizado de `mai-app`; nenhum texto do banco vai para a tela.

use mai_app::{OrganizeReport, UndoReport};
use mai_core::reading::UiLanguage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrganizeTexts {
    pub move_button: &'static str,
    pub cancel: &'static str,
    pub close: &'static str,
    pub undo: &'static str,
    pub confirm_title: &'static str,
    pub undo_title: &'static str,
    pub working_title: &'static str,
    pub result_title: &'static str,
    pub no_cancel: &'static str,
    pub checking: &'static str,
    pub import_running: &'static str,
    pub history: &'static str,
    pub history_empty: &'static str,
    pub nothing_left: &'static str,
    pub quit_title: &'static str,
    pub quit_body: &'static str,
    pub quit_wait: &'static str,
    pub quit_anyway: &'static str,
    pub reason_title: &'static str,
}

pub fn texts(language: UiLanguage) -> OrganizeTexts {
    match language {
        UiLanguage::Pt => OrganizeTexts {
            move_button: "Mover",
            cancel: "Cancelar",
            close: "Fechar",
            undo: "Desfazer",
            confirm_title: "Mover arquivos",
            undo_title: "Desfazer organização",
            working_title: "Organizando",
            result_title: "Resultado",
            no_cancel: "Não dá para cancelar agora. A operação termina, ou volta com segurança na próxima abertura se a MAI for fechada.",
            checking: "Conferindo se alguma organização ficou pela metade…",
            import_running: "Espere a importação terminar para organizar.",
            history: "Organizações feitas",
            history_empty: "Nenhuma organização feita ainda.",
            nothing_left: "Não há mais nada a mover com esse padrão. Nada foi alterado.",
            quit_title: "Fechar a MAI no meio da operação?",
            quit_body: "Os arquivos estão sendo movidos. Se você fechar agora, a operação termina ou volta com segurança na próxima abertura.",
            quit_wait: "Esperar",
            quit_anyway: "Fechar mesmo assim",
            reason_title: "Motivos das falhas",
        },
        UiLanguage::En => OrganizeTexts {
            move_button: "Move",
            cancel: "Cancel",
            close: "Close",
            undo: "Undo",
            confirm_title: "Move files",
            undo_title: "Undo organization",
            working_title: "Organizing",
            result_title: "Result",
            no_cancel: "This cannot be cancelled now. It finishes, or rolls back safely the next time MAI opens if you close it.",
            checking: "Checking whether an organization was left half-done…",
            import_running: "Wait for the import to finish before organizing.",
            history: "Past organizations",
            history_empty: "No organization done yet.",
            nothing_left: "Nothing is left to move with this pattern. Nothing was changed.",
            quit_title: "Close MAI in the middle of the operation?",
            quit_body: "Files are being moved. If you close now, the operation finishes or rolls back safely the next time MAI opens.",
            quit_wait: "Wait",
            quit_anyway: "Close anyway",
            reason_title: "Why some failed",
        },
    }
}

pub fn confirm_move(language: UiLanguage, count: usize, folder: &str) -> String {
    match language {
        UiLanguage::Pt => format!(
            "Mover {count} {} para {folder}? Eles saem do lugar atual. Você pode desfazer depois.",
            if count == 1 { "arquivo" } else { "arquivos" }
        ),
        UiLanguage::En => format!(
            "Move {count} {} to {folder}? They leave their current place. You can undo it later.",
            if count == 1 { "file" } else { "files" }
        ),
    }
}

pub fn move_label(language: UiLanguage, count: usize) -> String {
    match language {
        UiLanguage::Pt => format!("Mover {count} {}", if count == 1 { "arquivo" } else { "arquivos" }),
        UiLanguage::En => format!("Move {count} {}", if count == 1 { "file" } else { "files" }),
    }
}

/// O número planejado mudou desde a prévia: a tela mostra o novo e pede de novo.
pub fn changed(language: UiLanguage, count: usize, folder: &str) -> String {
    let base = confirm_move(language, count, folder);
    match language {
        UiLanguage::Pt => format!("O número de arquivos mudou desde a prévia. {base}"),
        UiLanguage::En => format!("The number of files changed since the preview. {base}"),
    }
}

pub fn confirm_undo(language: UiLanguage, count: i64, folder: &str) -> String {
    match language {
        UiLanguage::Pt => format!(
            "Desfazer a organização em {folder}? {count} {} voltam ao lugar de antes. Arquivo removido depois de organizado não volta, e nada é sobrescrito.",
            if count == 1 { "arquivo" } else { "arquivos" }
        ),
        UiLanguage::En => format!(
            "Undo the organization in {folder}? {count} {} go back to where they were. A file removed after organizing does not come back, and nothing is overwritten.",
            if count == 1 { "file" } else { "files" }
        ),
    }
}

pub fn progress(language: UiLanguage, finished: i64, total: i64) -> String {
    match language {
        UiLanguage::Pt => format!("{finished} de {total}"),
        UiLanguage::En => format!("{finished} of {total}"),
    }
}

pub fn history_line(language: UiLanguage, when: &str, folder: &str, moved: i64, failed: i64) -> String {
    let files = match (language, moved) {
        (UiLanguage::Pt, 1) => "1 arquivo".to_owned(),
        (UiLanguage::Pt, n) => format!("{n} arquivos"),
        (UiLanguage::En, 1) => "1 file".to_owned(),
        (UiLanguage::En, n) => format!("{n} files"),
    };
    let failures = match (language, failed) {
        (_, 0) => String::new(),
        (UiLanguage::Pt, n) => format!(" · {n} com falha"),
        (UiLanguage::En, n) => format!(" · {n} failed"),
    };
    format!("{when} · {folder} · {files}{failures}")
}

pub fn blocked(language: UiLanguage, code: &str) -> String {
    match language {
        UiLanguage::Pt => format!("O organizador está desligado: uma organização interrompida não pôde ser reparada ({code}). O resto do app funciona."),
        UiLanguage::En => format!("The organizer is off: an interrupted organization could not be repaired ({code}). The rest of the app works."),
    }
}

/// Texto de um código de falha sanitizado. Nunca inclui caminho.
pub fn reason(language: UiLanguage, code: &str) -> &'static str {
    let pt = language == UiLanguage::Pt;
    let pick = |pt_text, en_text| if pt { pt_text } else { en_text };
    match code {
        "path_traversal_or_symlink" | "rollback_path_traversal_or_symlink" => {
            pick("o caminho passa por um atalho ou sai da pasta autorizada", "the path goes through a link or leaves the allowed folder")
        }
        "untrusted_dir_permissions" | "rollback_untrusted_dir_permissions" => {
            pick("a pasta não é só sua ou tem permissões abertas", "the folder is not yours alone or is open to others")
        }
        "unexpected_concurrent_inode_change" | "rollback_unexpected_concurrent_inode_change" => {
            pick("o arquivo mudou enquanto era movido", "the file changed while it was being moved")
        }
        "destination_already_exists" | "rollback_destination_already_exists" => {
            pick("o destino já existe", "the destination already exists")
        }
        "source_not_found" | "rollback_source_not_found" => pick("o arquivo não está mais no lugar", "the file is no longer there"),
        "io_or_storage_error" | "rollback_io_or_storage_error" => {
            pick("erro de disco ou do acervo", "disk or library error")
        }
        "crash_conflict_both_present" | "crash_conflict_dst_hash_mismatch" | "src_and_dst_missing_after_crash" => {
            pick("a operação foi interrompida e o arquivo não pôde ser conferido", "the operation was interrupted and the file could not be verified")
        }
        "rollback_dst_occupied_by_other_file" => {
            pick("o lugar novo agora tem outro arquivo", "the new place now holds a different file")
        }
        "rollback_src_occupied_by_other_file" => {
            pick("o lugar de antes agora tem outro arquivo", "the old place now holds a different file")
        }
        "rollback_src_and_dst_missing" => pick("o arquivo foi removido depois de organizado", "the file was removed after organizing"),
        "rollback_restore_displaced_failed" | "occupant_restored_after_apply_failure" => {
            pick("o arquivo que estava no destino não pôde ser devolvido", "the file that was at the destination could not be put back")
        }
        "rollback_unsettled" => pick("a volta ficou pendente e será retomada", "the undo is pending and will resume"),
        _ => pick("motivo não identificado", "unidentified reason"),
    }
}

fn reasons_text(language: UiLanguage, reasons: &[(&'static str, usize)]) -> String {
    reasons.iter().map(|(code, n)| format!("• {n} × {}", reason(language, code))).collect::<Vec<_>>().join("\n")
}

pub fn apply_result(language: UiLanguage, report: &OrganizeReport) -> String {
    let head = match language {
        UiLanguage::Pt => format!(
            "Movidos: {} · Pulados: {} · Com falha: {}",
            report.moved, report.skipped, report.failed
        ),
        UiLanguage::En => format!("Moved: {} · Skipped: {} · Failed: {}", report.moved, report.skipped, report.failed),
    };
    if report.reasons.is_empty() { head } else { format!("{head}\n{}", reasons_text(language, &report.reasons)) }
}

pub fn undo_result(language: UiLanguage, report: &UndoReport) -> String {
    let head = match language {
        UiLanguage::Pt => format!("Devolvidos: {} · Com falha: {}", report.reverted, report.failed),
        UiLanguage::En => format!("Restored: {} · Failed: {}", report.reverted, report.failed),
    };
    if report.reasons.is_empty() { head } else { format!("{head}\n{}", reasons_text(language, &report.reasons)) }
}
