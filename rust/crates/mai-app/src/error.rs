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
    InvalidReadingDate,
    Progress(mai_core::progress::ProgressError),
    Session(mai_core::session::SessionError),
    BookInput(&'static str),
    DuplicateIsbn,
    DuplicateDoi,
    CatalogLookup,
    NotFound,
    ShelfNameRequired,
    ShelfNameTaken,
    ShelfMissing,
    Storage,
    Io,
    Reconcile(&'static str),
    /// O organizador recusou ou falhou; só o código sanitizado.
    Organize(&'static str),
    PreviewTemplate(String),
    /// Código do catálogo numa cópia de segurança sob demanda.
    Backup(&'static str),
    Restore(&'static str),
    Export(&'static str),
    Cover(crate::CoverRefusal),
    /// Mesclagem recusada ou sem a cópia de segurança; nada foi alterado.
    Merge(crate::MergeRefusal),
    /// A MAI está offline: nenhum pedido saiu.
    Offline,
    /// Crossref e DataCite responderam, e nenhum conhece o identificador.
    WorkUnknown,
    /// Download do PDF aberto (DB-5): só o tipo da falha e o host.
    Download(mai_providers::download::DownloadError),
}

impl From<CatalogError> for AppError {
    fn from(e: CatalogError) -> Self {
        Self::Catalog(e.code)
    }
}

impl From<mai_core::ports::PortError> for AppError {
    fn from(e: mai_core::ports::PortError) -> Self {
        match e {
            mai_core::ports::PortError::Progress(error) => Self::Progress(error),
            mai_core::ports::PortError::Session(error) => Self::Session(error),
            mai_core::ports::PortError::NotFound(_) => Self::NotFound,
            _ => Self::Storage,
        }
    }
}

impl AppError {
    /// O acervo só abre depois da atualização de estrutura (que a pessoa pede na tela).
    pub fn needs_upgrade(&self) -> bool {
        *self == Self::Catalog(catalog::DB_UPGRADE_REQUIRES_AUTHORIZATION.code)
    }

    pub fn message(&self) -> String {
        match self {
            Self::Catalog(code) if *code == catalog::DB_LOCKED.code => {
                "Acervo em uso por outro processo do MAI. Feche-o e tente de novo.".into()
            }
            Self::Catalog(code) if *code == catalog::DB_UPGRADE_REQUIRES_AUTHORIZATION.code => {
                "Este acervo precisa de uma atualização de estrutura. Nada foi alterado. Use \"Atualizar \
                 este acervo\" para fazê-la com uma cópia de segurança antes (ou, no terminal, \
                 `mai-init-db --check` com MAI_DB_PATH apontando para ele)."
                    .into()
            }
            Self::Catalog(code) if *code == catalog::DB_IDENTITY_MISMATCH.code => {
                "O acervo mudou depois da conferência. Nada foi alterado. Confira de novo antes de atualizar."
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
            Self::InvalidReadingDate => "Data inválida: use AAAA-MM-DD, respeite início e término e inclua as sessões já registradas.".into(),
            Self::Progress(error) => match error {
                mai_core::progress::ProgressError::BothFormats => "Informe página ou porcentagem, não ambos.",
                mai_core::progress::ProgressError::NegativePage => "A página deve ser maior ou igual a zero.",
                mai_core::progress::ProgressError::BeyondTotal => "A página ultrapassa o total do livro.",
                mai_core::progress::ProgressError::InvalidPercentage => "A porcentagem deve estar entre 0 e 100.",
            }.into(),
            Self::Session(error) => match error {
                mai_core::session::SessionError::InvalidDate => "A data da sessão deve ser válida, estar dentro do período da leitura e não pode ser futura.",
                mai_core::session::SessionError::InvalidPages => "As páginas da sessão devem ser válidas e a final não pode ser menor que a inicial.",
                mai_core::session::SessionError::BeyondTotal => "A página final ultrapassa o total do livro.",
                mai_core::session::SessionError::InvalidDuration => "A duração da sessão deve ser maior que zero.",
            }.into(),
            Self::BookInput(message) => (*message).into(),
            Self::DuplicateIsbn => "Já existe uma edição com esse ISBN no seu acervo.".into(),
            Self::DuplicateDoi => "Já existe uma edição com esse DOI no seu acervo.".into(),
            Self::CatalogLookup => "Os catálogos não responderam agora. Tente de novo em instantes ou cadastre manualmente.".into(),
            Self::NotFound => "Livro não encontrado.".into(),
            Self::ShelfNameRequired => "Informe o nome da estante.".into(),
            Self::ShelfNameTaken => "Já existe uma estante com esse nome neste nível.".into(),
            Self::ShelfMissing => "Essa estante não existe mais.".into(),
            Self::Storage => "Falha ao ler ou gravar o acervo.".into(),
            Self::Io => "Falha de acesso a arquivo.".into(),
            Self::Reconcile(code) => format!(
                "Há uma organização de arquivos interrompida que não pôde ser reparada ({code}). \
                 A importação e o organizador ficaram bloqueados."
            ),
            Self::Merge(refusal) => refusal.message().into(),
            Self::Organize(code) => format!(
                "Não foi possível concluir a organização ({code}). Nenhum arquivo foi sobrescrito; \
                 o que já foi movido continua desfazível em Dados."
            ),
            Self::PreviewTemplate(detail) => format!("Padrão de nome inválido. {detail}"),
            Self::Backup(code) if *code == catalog::DB_BACKUP_DIR_IS_DB_DIR.code => {
                "Escolha uma pasta fora da pasta do acervo. Nada foi gravado.".into()
            }
            Self::Backup(code) if *code == catalog::DB_BACKUP_DIR_VOLATILE.code => {
                "Essa pasta fica na memória e some ao desligar. Escolha uma pasta em disco. Nada foi gravado.".into()
            }
            Self::Backup(code) if *code == catalog::DB_DIR_INSECURE.code => {
                "A pasta da cópia precisa ser uma pasta real (sem atalho), sua e não gravável por outras contas. \
                 Nada foi gravado."
                    .into()
            }
            Self::Backup(code) if *code == catalog::DB_PATH_SYMLINK.code => {
                "O caminho da pasta passa por um atalho (link). Escolha a pasta real. Nada foi gravado.".into()
            }
            Self::Backup(code) => {
                format!("Não foi possível gravar a cópia de segurança ({code}). O acervo não foi alterado.")
            }
            Self::Restore(why) => format!("Não foi possível restaurar: {why}. Nenhum acervo foi alterado."),
            Self::Export(why) => format!("Não foi possível exportar: {why}."),
            Self::Offline => "A MAI está offline (ou a busca online está desligada em Dados › Internet). Nada foi enviado.".into(),
            Self::WorkUnknown => "Nem o Crossref nem o DataCite conhecem esse identificador. Confira o DOI ou o arXiv.".into(),
            Self::Download(error) => format!("O PDF não foi baixado: {error}. O artigo continua cadastrado, sem arquivo."),
            Self::Cover(_) => "Não foi possível usar essa capa. Nada foi alterado.".into(),
        }
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for AppError {}
