use std::path::{Path, PathBuf};

use mai_core::namer::{self, TemplateError};
use mai_runtime::error::RuntimeError;
use mai_runtime::organizer::preview_paths;

use crate::{AppError, Library};

pub const DEFAULT_ORGANIZE_TEMPLATE: &str = namer::SAFE_TEMPLATE;

pub struct OrganizationPreview {
    pub planned: usize,
    pub paths: Vec<ProposedPath>,
}

pub struct ProposedPath {
    pub from: String,
    pub to: String,
    pub status: ProposedStatus,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ProposedStatus {
    Planned,
    AlreadyInPlace,
    DuplicateDestination,
    UnavailablePath,
}

fn template_error(error: TemplateError) -> AppError {
    let detail = match error {
        TemplateError::AbsolutePathNotAllowed => "Comece com o nome de uma pasta ou um campo, não com uma barra.",
        TemplateError::RelativeTraversalNotAllowed => "Remova os trechos . e .. do caminho.",
        TemplateError::EscapedBracesNotAllowed | TemplateError::UnmatchedBrace => "Use um par de chaves em volta de cada campo.",
        TemplateError::InvalidKey(_) => "Use campos aceitos, como {title}, {author_last}, {year} e {ext}.",
        TemplateError::EmptyDestination => "Informe um padrão que gere um nome de arquivo.",
    };
    AppError::PreviewTemplate(detail.into())
}

impl Library {
    /// A interface só usa as pastas de organização que já foram autorizadas no acervo.
    pub fn preview_organization(&self, destination: &Path, template: &str) -> Result<OrganizationPreview, AppError> {
        if !self.config.library_dirs.iter().any(|root| root == destination) {
            return Err(AppError::Folder(destination.to_owned(), "escolha uma pasta de organização do acervo"));
        }
        let template = template.trim();
        if template.len() > 512 || template.chars().any(char::is_control) {
            return Err(AppError::PreviewTemplate("Use uma única linha de até 512 bytes.".into()));
        }
        namer::validate_template_syntax(template).map_err(template_error)?;
        let paths = preview_paths(self.pool(), &self.roots, destination, template)
            .map_err(|error| match error {
                RuntimeError::ForbiddenRoot | RuntimeError::UntrustedDir | RuntimeError::PathTraversalOrSymlink | RuntimeError::NotFound => {
                    AppError::Folder(PathBuf::from(destination), "a pasta precisa existir, estar autorizada e ser acessível sem atalhos")
                }
                RuntimeError::Storage => AppError::Storage,
                _ => AppError::Io,
            })?.into_iter().map(|op| {
                let status = match (op.status.as_str(), op.reason.as_deref()) {
                    ("planned", _) => ProposedStatus::Planned,
                    (_, Some("already_in_place")) => ProposedStatus::AlreadyInPlace,
                    (_, Some("duplicate_destination_in_manifest")) => ProposedStatus::DuplicateDestination,
                    _ => ProposedStatus::UnavailablePath,
                };
                ProposedPath { from: op.src_path, to: op.dst_path, status }
            }).collect::<Vec<_>>();
        let planned = paths.iter().filter(|p| p.status == ProposedStatus::Planned).count();
        Ok(OrganizationPreview { planned, paths })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mai_core::ports::PortError;
    use rusqlite::params;
    use std::os::unix::fs::DirBuilderExt;

    #[test]
    fn previews_paths_and_collisions_without_creating_files_or_manifests() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let home = root.join("home");
        std::fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let destination = home.join("organizados");
        std::fs::DirBuilder::new().mode(0o700).create(&destination).unwrap();
        let dirs = crate::AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let mut config = library.config().clone();
        config.library_dirs.push(destination.clone());
        drop(library);
        let library = Library::open(&dirs, config).unwrap();
        assert!(library.preview_organization(&destination, "{title}.{ext}").unwrap().paths.is_empty());
        assert!(matches!(library.preview_organization(&destination, "../{title}.pdf"), Err(AppError::PreviewTemplate(_))));
        assert!(matches!(library.preview_organization(&root, "{title}.{ext}"), Err(AppError::Folder(..))));

        for name in ["original.pdf", "outra-copia.pdf"] {
            std::fs::write(library.config().uploads_dir.join(name), b"ebook de teste").unwrap();
        }
        library.pool().write_immediate(|conn| {
            conn.execute_batch("INSERT INTO work(id,title) VALUES (1,'Título'); INSERT INTO edition(id,work_id) VALUES (1,1);")
                .map_err(|error| PortError::Storage(error.to_string()))?;
            for name in ["original.pdf", "outra-copia.pdf"] {
                conn.execute("INSERT INTO file(edition_id,path,ext) VALUES (1,?1,'pdf')",
                    params![library.config().uploads_dir.join(name).to_string_lossy()])
                    .map_err(|error| PortError::Storage(error.to_string()))?;
            }
            Ok(())
        }).unwrap();
        let preview = library.preview_organization(&destination, "Livros/{title}.{ext}").unwrap();
        assert_eq!(preview.planned, 1);
        assert_eq!(preview.paths.len(), 2);
        assert_eq!(preview.paths[0].to, destination.join("Livros/Titulo.pdf").to_string_lossy());
        assert_eq!(preview.paths[1].status, ProposedStatus::DuplicateDestination);
        assert!(std::fs::read_dir(&destination).unwrap().next().is_none());
        assert!(preview.paths.iter().all(|p| std::fs::read(&p.from).unwrap() == b"ebook de teste"));
        let count: i64 = library.pool().read(|conn| {
            conn.query_row("SELECT COUNT(*) FROM organize_manifest", [], |r| r.get(0))
                .map_err(|error| PortError::Storage(error.to_string()))
        }).unwrap();
        assert_eq!(count, 0);
    }
}
