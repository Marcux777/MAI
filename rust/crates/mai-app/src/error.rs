use std::path::PathBuf;

use mai_runtime::catalog::{self, CatalogError};

/// Erros mostrados ao usuário. `message` é texto local, sem dados de terceiros.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppError {
    Catalog(&'static str),
    ConfigUnreadable(PathBuf),
    Folder(PathBuf, &'static str),
    AlreadyExists(PathBuf),
    InvalidRating,
    BookInput(&'static str),
    DuplicateIsbn,
    CatalogLookup,
    NotFound,
    ShelfNameRequired,
    ShelfNameTaken,
    ShelfMissing,
    Storage,
    Io,
    Reconcile(&'static str),
    PreviewTemplate(String),
}

impl From<CatalogError> for AppError {
    fn from(e: CatalogError) -> Self {
        Self::Catalog(e.code)
    }
}

impl From<mai_core::ports::PortError> for AppError {
    fn from(e: mai_core::ports::PortError) -> Self {
        match e {
            mai_core::ports::PortError::NotFound(_) => Self::NotFound,
            _ => Self::Storage,
        }
    }
}

impl AppError {
    pub fn message(&self) -> String {
        match self {
            Self::Catalog(code) if *code == catalog::DB_LOCKED.code => {
                "Acervo em uso por outro processo do MAI. Feche-o e tente de novo.".into()
            }
            Self::Catalog(code) if *code == catalog::DB_UPGRADE_REQUIRES_AUTHORIZATION.code => {
                "Este acervo precisa de uma atualização de estrutura, que a interface ainda não faz. \
                 Nada foi alterado. No terminal, rode `mai-init-db --check` com MAI_DB_PATH apontando para ele."
                    .into()
            }
            Self::Catalog(code) if *code == catalog::DB_NOT_FOUND.code => {
                "O acervo configurado não foi encontrado. Nada foi criado.".into()
            }
            Self::Catalog(code) if *code == catalog::DB_ALREADY_EXISTS.code => {
                "Já existe um arquivo nesse caminho. Nada foi alterado.".into()
            }
            Self::Catalog(code) => format!("Não foi possível abrir o acervo ({code}). Nada foi alterado."),
            Self::ConfigUnreadable(path) => format!(
                "A configuração em {} está ilegível. Ela não foi regravada.",
                path.display()
            ),
            Self::Folder(path, why) => format!("Pasta recusada: {} ({why}).", path.display()),
            Self::AlreadyExists(path) => {
                format!("Já existe um arquivo em {}. Escolha outro caminho.", path.display())
            }
            Self::InvalidRating => "Nota inválida: use de 0,5 a 5, em passos de meia estrela.".into(),
            Self::BookInput(message) => (*message).into(),
            Self::DuplicateIsbn => "Já existe uma edição com esse ISBN no seu acervo.".into(),
            Self::CatalogLookup => "A busca online está indisponível. Você pode cadastrar manualmente.".into(),
            Self::NotFound => "Livro não encontrado.".into(),
            Self::ShelfNameRequired => "Informe o nome da estante.".into(),
            Self::ShelfNameTaken => "Já existe uma estante com esse nome neste nível.".into(),
            Self::ShelfMissing => "Essa estante não existe mais.".into(),
            Self::Storage => "Falha ao ler ou gravar o acervo.".into(),
            Self::Io => "Falha de acesso a arquivo.".into(),
            Self::Reconcile(code) => format!(
                "Há uma organização de arquivos interrompida que não pôde ser reparada ({code}). \
                 A importação ficou bloqueada."
            ),
            Self::PreviewTemplate(detail) => format!("Padrão de nome inválido. {detail}"),
        }
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for AppError {}
