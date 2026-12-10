//! Textos da busca automática de metadados (SPEC-META M1, M11): a barra de status e Configurações > Internet.

use mai_core::reading::UiLanguage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnrichTexts {
    pub internet_on: &'static str,
    pub automatic: &'static str,
    pub internet_off: &'static str,
    pub sources: &'static str,
    pub stop: &'static str,
}

pub fn texts(language: UiLanguage) -> EnrichTexts {
    match language {
        UiLanguage::Pt => EnrichTexts {
            internet_on: "Consultas ligadas. Para identificar um livro, a MAI envia o ISBN, o DOI, o id do arXiv ou o \
                título e o primeiro autor ao Open Library, ao Google Books (só com chave de API), ao BookBrainz, ao Crossref, ao DataCite e \
                ao OpenAlex, a cada um só o que ele precisa. Em Adicionar livro, envia o termo que você buscar ao Open \
                Library e ao Google Books. Esses serviços veem o seu endereço IP. Nada mais sai do computador.",
            automatic: "Ao abrir o acervo, a MAI busca sozinha os dados dos livros ainda não identificados. Ao \
                importar, o título pode vir do nome do arquivo; na busca automática, um título que é só o nome do \
                arquivo não é enviado.",
            internet_off: "Consultas desligadas. Nada sai do computador: os arquivos são catalogados só com os dados \
                que eles trazem, e a busca em Adicionar livro fica indisponível.",
            sources: "Open Library, Google Books, BookBrainz, Crossref, DataCite, OpenAlex",
            stop: "Parar",
        },
        UiLanguage::En => EnrichTexts {
            internet_on: "Lookups are on. To identify a book, MAI sends the ISBN, DOI, arXiv id, or the title and \
                first author to Open Library, Google Books (only with an API key), BookBrainz, Crossref, DataCite and OpenAlex, each one \
                only what it needs. In Add book, it sends the term you search to Open Library and Google Books. These \
                services see your IP address. Nothing else leaves your computer.",
            automatic: "When the library opens, MAI looks up the books not yet identified on its own. On import, the \
                title may come from the file name; in the automatic lookup, a title that is only the file name is \
                not sent.",
            internet_off: "Lookups are off. Nothing leaves your computer: files are catalogued only with the data they \
                carry, and the search in Add book is unavailable.",
            sources: "Open Library, Google Books, BookBrainz, Crossref, DataCite, OpenAlex",
            stop: "Stop",
        },
    }
}

/// "Buscando dados: X de N", com X contando o livro em curso.
pub fn progress_line(language: UiLanguage, handled: usize, total: usize) -> String {
    let current = (handled + 1).min(total);
    match language {
        UiLanguage::Pt => format!("Buscando dados: {current} de {total}"),
        UiLanguage::En => format!("Looking up data: {current} of {total}"),
    }
}
