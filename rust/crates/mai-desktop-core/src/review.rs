//! Textos da fila de revisão e da mesclagem (SPEC P3), em português e inglês, e o que a mesclagem faz com cada
//! campo, para a tela mostrar antes de confirmar. Sem GTK e sem banco.

use mai_app::MergeRefusal;
use mai_core::domain::EditionDetail;
use mai_core::reading::UiLanguage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReviewTexts {
    pub title: &'static str,
    pub open: &'static str,
    pub empty: &'static str,
    pub use_candidate: &'static str,
    pub reject: &'static str,
    pub manual: &'static str,
    pub merge_with: &'static str,
    pub save: &'static str,
    pub cancel: &'static str,
    pub close: &'static str,
    pub no_candidates: &'static str,
    pub offline_note: &'static str,
    pub field_title: &'static str,
    pub field_authors: &'static str,
    pub field_isbn: &'static str,
    pub field_publisher: &'static str,
    pub field_year: &'static str,
    pub field_pages: &'static str,
    pub field_language: &'static str,
    pub bad_number: &'static str,
    pub merge_title: &'static str,
    pub suggestions: &'static str,
    pub no_suggestions: &'static str,
    pub search_hint: &'static str,
    pub search: &'static str,
    pub no_results: &'static str,
    pub keeps: &'static str,
    pub comes: &'static str,
    pub lost: &'static str,
    pub swap: &'static str,
    pub confirm_merge: &'static str,
    pub merging: &'static str,
    pub merged: &'static str,
    pub backup_plan: &'static str,
    pub backup_where: &'static str,
    pub backup_delete: &'static str,
    pub no_undo: &'static str,
    pub isbn_taken: &'static str,
    pub merge_with_that: &'static str,
    /// Aviso na ficha: há outro livro com o mesmo título e autor (QA F7).
    pub looks_same: &'static str,
    pub compare_merge: &'static str,
}

pub fn texts(language: UiLanguage) -> ReviewTexts {
    match language {
        UiLanguage::Pt => ReviewTexts {
            title: "Revisão de identificações",
            open: "Revisão",
            empty: "Nada para revisar. Os livros com pontuação intermediária aparecem aqui.",
            use_candidate: "Usar este",
            reject: "Nenhum serve",
            manual: "Corrigir à mão…",
            merge_with: "Mesclar com…",
            save: "Salvar",
            cancel: "Cancelar",
            close: "Fechar",
            no_candidates: "Sem candidatos guardados.",
            offline_note: "Os candidatos já estavam guardados: esta tela não usa a internet.",
            field_title: "Título",
            field_authors: "Autores (separe por ponto e vírgula)",
            field_isbn: "ISBN",
            field_publisher: "Editora",
            field_year: "Ano",
            field_pages: "Páginas",
            field_language: "Idioma",
            bad_number: "Informe o ano e as páginas em números ou deixe em branco.",
            merge_title: "Mesclar livros",
            suggestions: "Parecem o mesmo livro",
            no_suggestions: "Nenhuma sugestão por título e autor. Use a busca.",
            search_hint: "Título, autor, série, editora, etiqueta ou ISBN",
            search: "Buscar",
            no_results: "Nenhum livro encontrado.",
            keeps: "Fica",
            comes: "Vem do outro",
            lost: "Se perde",
            swap: "Trocar qual livro fica",
            confirm_merge: "Mesclar",
            merging: "Guardando a cópia de segurança e mesclando…",
            merged: "Livros mesclados.",
            backup_plan: "Antes de mesclar, a MAI vai criar uma cópia de segurança nesta pasta.",
            backup_where: "Cópia de segurança criada antes da mesclagem",
            backup_delete: "A MAI guarda apenas a cópia da última mesclagem.",
            no_undo: "Esta ação não tem botão de desfazer. Para recuperar a versão anterior em outro acervo, use Configurações → Restaurar de uma cópia.",
            isbn_taken: "Esse ISBN já pertence a outro livro. Nada foi gravado.",
            merge_with_that: "Mesclar com esse livro",
            looks_same: "Parece o mesmo livro que outro do acervo. Compare e, se for, mescle os dois:",
            compare_merge: "Comparar e mesclar",
        },
        UiLanguage::En => ReviewTexts {
            title: "Identification review",
            open: "Review",
            empty: "Nothing to review. Books with a middling match score show up here.",
            use_candidate: "Use this",
            reject: "None fits",
            manual: "Fix by hand…",
            merge_with: "Merge with…",
            save: "Save",
            cancel: "Cancel",
            close: "Close",
            no_candidates: "No candidates stored.",
            offline_note: "The candidates were already stored: this screen does not use the internet.",
            field_title: "Title",
            field_authors: "Authors (separate with semicolons)",
            field_isbn: "ISBN",
            field_publisher: "Publisher",
            field_year: "Year",
            field_pages: "Pages",
            field_language: "Language",
            bad_number: "Enter year and pages as numbers or leave them blank.",
            merge_title: "Merge books",
            suggestions: "Look like the same book",
            no_suggestions: "No suggestion by title and author. Use search.",
            search_hint: "Title, author, series, publisher, tag or ISBN",
            search: "Search",
            no_results: "No book found.",
            keeps: "Stays",
            comes: "Comes from the other",
            lost: "Is lost",
            swap: "Swap which book stays",
            confirm_merge: "Merge",
            merging: "Saving the safety copy and merging…",
            merged: "Books merged.",
            backup_plan: "Before merging, MAI will create a backup in this folder.",
            backup_where: "Backup created before merging",
            backup_delete: "MAI keeps only the backup from the latest merge.",
            no_undo: "There is no undo button. To recover the previous version in a separate library, use Settings → Restore from backup.",
            isbn_taken: "That ISBN already belongs to another book. Nothing was saved.",
            merge_with_that: "Merge with that book",
            looks_same: "This looks like the same book as another one in your library. Compare them and merge if so:",
            compare_merge: "Compare and merge",
        },
    }
}

pub fn score_text(language: UiLanguage, thousandths: i64) -> String {
    let tenths = (thousandths + 5) / 10;
    match language {
        UiLanguage::Pt => format!("Pontuação {tenths}%"),
        UiLanguage::En => format!("Score {tenths}%"),
    }
}

pub fn pending_label(language: UiLanguage, count: i64) -> String {
    match language {
        UiLanguage::Pt => format!("Revisão ({count})"),
        UiLanguage::En => format!("Review ({count})"),
    }
}

pub fn refusal(language: UiLanguage, refusal: MergeRefusal) -> &'static str {
    match (language, refusal) {
        (UiLanguage::Pt, r) => r.message(),
        (UiLanguage::En, MergeRefusal::SameEdition) => "Pick two different books. Nothing was changed.",
        (UiLanguage::En, MergeRefusal::Missing) => "One of the books no longer exists. Nothing was changed.",
        (UiLanguage::En, MergeRefusal::OrganizerBusy) => {
            "A file organization is in progress for one of these books. Wait for it to finish. Nothing was changed."
        }
        (UiLanguage::En, MergeRefusal::BackupFailed) => "Could not save the safety copy first. The merge was not done.",
    }
}

/// O que a mesclagem faz, calculado dos dois livros, para a tela mostrar lado a lado.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MergePlan {
    /// Campos vazios do que fica que recebem o valor do outro: (nome do campo, valor).
    pub fills: Vec<(&'static str, String)>,
    pub tags: Vec<String>,
    pub identifiers: Vec<String>,
    pub files: usize,
}

pub fn merge_plan(language: UiLanguage, keep: &EditionDetail, other: &EditionDetail) -> MergePlan {
    let pt = language == UiLanguage::Pt;
    let name = |pt_name, en_name| if pt { pt_name } else { en_name };
    let mut plan = MergePlan { files: other.files.len(), ..Default::default() };
    let blank = |value: &Option<String>| value.as_deref().is_none_or(str::is_empty);
    if blank(&keep.publisher) {
        if let Some(value) = other.publisher.clone().filter(|v| !v.is_empty()) {
            plan.fills.push((name("Editora", "Publisher"), value));
        }
    }
    if keep.year.is_none() {
        if let Some(year) = other.year {
            plan.fills.push((name("Ano", "Year"), year.to_string()));
        }
    }
    if keep.pages.is_none() {
        if let Some(pages) = other.pages {
            plan.fills.push((name("Páginas", "Pages"), pages.to_string()));
        }
    }
    if blank(&keep.language) {
        if let Some(value) = other.language.clone().filter(|v| !v.is_empty()) {
            plan.fills.push((name("Idioma", "Language"), value));
        }
    }
    if keep.rating.is_none() {
        if let Some(rating) = other.rating {
            plan.fills.push((name("Nota", "Rating"), format!("{rating}")));
        }
    }
    if blank(&keep.description) {
        if let Some(value) = other.description.clone().filter(|v| !v.is_empty()) {
            plan.fills.push((name("Descrição", "Description"), value.chars().take(80).collect()));
        }
    }
    if keep.authors.is_empty() && !other.authors.is_empty() {
        plan.fills.push((name("Autores", "Authors"), other.authors.join(", ")));
    }
    plan.tags = other.tags.iter().filter(|tag| !keep.tags.contains(tag)).cloned().collect();
    plan.identifiers = other.identifiers.iter().map(|row| format!("{} {}", row.scheme, row.value)).collect();
    plan
}

pub fn files_label(language: UiLanguage, count: usize) -> String {
    match language {
        UiLanguage::Pt => crate::plural(count, "arquivo", "arquivos"),
        UiLanguage::En => crate::plural(count, "file", "files"),
    }
}

/// Texto do que vem do outro livro.
pub fn plan_lines(language: UiLanguage, plan: &MergePlan) -> Vec<String> {
    let pt = language == UiLanguage::Pt;
    let mut lines: Vec<String> = plan.fills.iter().map(|(field, value)| format!("{field}: {value}")).collect();
    if plan.files > 0 {
        let files = files_label(language, plan.files);
        lines.push(if pt { format!("{files} no local de origem") } else { format!("{files} in place") });
    }
    if !plan.tags.is_empty() {
        lines.push(format!("{}: {}", if pt { "Marcadores" } else { "Tags" }, plan.tags.join(", ")));
    }
    if !plan.identifiers.is_empty() {
        lines.push(format!("{}: {}", if pt { "Identificadores" } else { "Identifiers" }, plan.identifiers.join(", ")));
    }
    lines.push(if pt {
        "Leituras, estantes e dados de provedor que o outro livro tem e este não".to_owned()
    } else {
        "Readings, shelves and provider data the other book has and this one lacks".to_owned()
    });
    lines
}

/// O que se perde: só o registro do outro livro.
pub fn lost_line(language: UiLanguage, other_title: &str) -> String {
    match language {
        UiLanguage::Pt => format!("O registro de “{other_title}” (os arquivos em disco não são apagados)"),
        UiLanguage::En => format!("The record of “{other_title}” (files on disk are not deleted)"),
    }
}

pub fn confirm_line(language: UiLanguage, keep_title: &str, other_title: &str) -> String {
    match language {
        UiLanguage::Pt => format!("Mesclar “{other_title}” em “{keep_title}”? “{other_title}” deixa de existir como livro à parte."),
        UiLanguage::En => format!("Merge “{other_title}” into “{keep_title}”? “{other_title}” stops existing as a separate book."),
    }
}
