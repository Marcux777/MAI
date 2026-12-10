//! Textos das telas de capa (SPEC P1.7), em português e inglês, sem GTK e sem banco.

use mai_app::CoverRefusal;
use mai_core::reading::UiLanguage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoverTexts {
    pub menu: &'static str,
    pub from_file: &'static str,
    pub from_search: &'static str,
    pub remove: &'static str,
    pub undo: &'static str,
    pub offline: &'static str,
    pub preview_title: &'static str,
    pub use_cover: &'static str,
    pub cancel: &'static str,
    pub search_title: &'static str,
    pub search_button: &'static str,
    pub searching: &'static str,
    pub no_results: &'static str,
    pub choose_result: &'static str,
    pub sent_terms: &'static str,
    pub downloading: &'static str,
    pub file_filter: &'static str,
    pub add_label: &'static str,
    pub add_none: &'static str,
    pub add_chosen: &'static str,
    pub add_clear: &'static str,
    pub add_from_result: &'static str,
    pub add_saved_failed: &'static str,
}

pub fn texts(language: UiLanguage) -> CoverTexts {
    match language {
        UiLanguage::Pt => CoverTexts {
            menu: "Capa",
            from_file: "Escolher arquivo…",
            from_search: "Buscar online…",
            remove: "Remover capa",
            undo: "Desfazer",
            offline: "A busca online está desligada em Configurações › Internet.",
            preview_title: "Prévia da capa",
            use_cover: "Usar esta capa",
            cancel: "Cancelar",
            search_title: "Buscar capa online",
            search_button: "Buscar",
            searching: "Buscando capas…",
            no_results: "Nenhuma capa encontrada. A capa atual continua.",
            choose_result: "Escolha um resultado para ver a prévia.",
            sent_terms: "Só o ISBN, ou o título e o autor, são enviados ao Open Library e ao Google Books. Nada do seu acervo é enviado.",
            downloading: "Baixando a imagem…",
            file_filter: "Imagens PNG ou JPEG",
            add_label: "Capa (opcional)",
            add_none: "Sem capa",
            add_chosen: "Capa escolhida",
            add_clear: "Tirar capa",
            add_from_result: "Usar a capa do resultado",
            add_saved_failed: "O livro foi cadastrado, mas a capa não pôde ser gravada.",
        },
        UiLanguage::En => CoverTexts {
            menu: "Cover",
            from_file: "Choose file…",
            from_search: "Search online…",
            remove: "Remove cover",
            undo: "Undo",
            offline: "Online search is off in Settings › Internet.",
            preview_title: "Cover preview",
            use_cover: "Use this cover",
            cancel: "Cancel",
            search_title: "Search cover online",
            search_button: "Search",
            searching: "Searching covers…",
            no_results: "No cover found. The current cover stays.",
            choose_result: "Pick a result to preview it.",
            sent_terms: "Only the ISBN, or the title and author, are sent to Open Library and Google Books. Nothing from your library is sent.",
            downloading: "Downloading the image…",
            file_filter: "PNG or JPEG images",
            add_label: "Cover (optional)",
            add_none: "No cover",
            add_chosen: "Cover chosen",
            add_clear: "Clear cover",
            add_from_result: "Use the result's cover",
            add_saved_failed: "The book was added, but the cover could not be saved.",
        },
    }
}

/// O que dizer quando a capa é recusada. Nada foi alterado em nenhum dos casos.
pub fn refusal(language: UiLanguage, refusal: CoverRefusal) -> &'static str {
    use CoverRefusal::*;
    match (language, refusal) {
        (UiLanguage::Pt, TooBig) => "A imagem passa de 2 MiB. Nada foi alterado.",
        (UiLanguage::Pt, NotAnImage) => "Só PNG ou JPEG são aceitos. Nada foi alterado.",
        (UiLanguage::Pt, BadSize) => "A imagem precisa ter de 1 a 4096 px de lado. Nada foi alterado.",
        (UiLanguage::Pt, NotRegular) => "Esse caminho não é um arquivo comum. Nada foi alterado.",
        (UiLanguage::Pt, Unreadable) => "Não foi possível ler o arquivo. Nada foi alterado.",
        (UiLanguage::Pt, Offline) => "A busca online está desligada. Nada foi alterado.",
        (UiLanguage::Pt, Download(_)) => "Não foi possível baixar a capa. Nada foi alterado.",
        (UiLanguage::Pt, NoPrevious) => "Não há capa anterior. Nada foi alterado.",
        (UiLanguage::En, TooBig) => "The image is over 2 MiB. Nothing was changed.",
        (UiLanguage::En, NotAnImage) => "Only PNG or JPEG are accepted. Nothing was changed.",
        (UiLanguage::En, BadSize) => "The image must be 1 to 4096 px on each side. Nothing was changed.",
        (UiLanguage::En, NotRegular) => "That path is not a regular file. Nothing was changed.",
        (UiLanguage::En, Unreadable) => "Could not read the file. Nothing was changed.",
        (UiLanguage::En, Offline) => "Online search is off. Nothing was changed.",
        (UiLanguage::En, Download(_)) => "Could not download the cover. Nothing was changed.",
        (UiLanguage::En, NoPrevious) => "There is no previous cover. Nothing was changed.",
    }
}
