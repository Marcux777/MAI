//! Acervo sintético para as capturas e o teste de tela: dados de exemplo, numa pasta temporária.
//! Passa pela importação real, sem provedores online.

use std::fs;
use std::path::Path;

use mai_core::domain::{BookPatch, ExtractedMetadata};
use mai_core::ports::{BookRepository, FileExtractor, PortError};
use mai_db::SqliteBookRepository;

use crate::{AppDirs, AppError, ImportStatus, Library};

struct Sample {
    title: &'static str,
    author: &'static str,
    pages: i32,
    year: i32,
    tags: &'static [&'static str],
    read: bool,
    rating: Option<f64>,
    favorite: bool,
}

// uma linha por livro na tabela abaixo
#[allow(clippy::too_many_arguments)]
const fn sample(
    title: &'static str,
    author: &'static str,
    pages: i32,
    year: i32,
    tags: &'static [&'static str],
    read: bool,
    rating: Option<f64>,
    favorite: bool,
) -> Sample {
    Sample { title, author, pages, year, tags, read, rating, favorite }
}

/// Do mais antigo para o mais novo; o último é o destaque do Início.
const SAMPLES: &[Sample] = &[
    sample("O Alienista", "Machado de Assis", 96, 1882, &["clássicos"], true, Some(3.5), false),
    sample("Memórias Póstumas de Brás Cubas", "Machado de Assis", 256, 1881, &["romance", "clássicos"], true, Some(5.0), false),
    sample("Capitães da Areia", "Jorge Amado", 280, 1937, &["romance"], true, Some(4.0), false),
    sample("O Hobbit", "J. R. R. Tolkien", 336, 1937, &["fantasia"], true, Some(4.0), false),
    sample("1984", "George Orwell", 416, 1949, &["ficção científica"], true, Some(5.0), false),
    sample("Dom Casmurro", "Machado de Assis", 256, 1899, &["romance", "clássicos"], true, Some(4.5), true),
    sample("A Hora da Estrela", "Clarice Lispector", 88, 1977, &["romance"], true, Some(5.0), true),
    sample("Fundação", "Isaac Asimov", 320, 1951, &["ficção científica"], false, None, false),
    sample("O Quinze", "Rachel de Queiroz", 160, 1930, &["romance"], false, None, false),
    sample("Água Viva", "Clarice Lispector", 96, 1973, &["romance"], false, None, false),
    sample("A Mão Esquerda da Escuridão", "Ursula K. Le Guin", 336, 1969, &["ficção científica"], false, None, false),
    sample("Vidas Secas", "Graciliano Ramos", 176, 1938, &["romance", "clássicos"], false, None, false),
    sample("Duna", "Frank Herbert", 680, 1965, &["ficção científica"], false, None, false),
    sample("Torto Arado", "Itamar Vieira Junior", 264, 2019, &["romance"], false, None, true),
];

struct FromSample<'a>(&'a Sample);

impl FileExtractor for FromSample<'_> {
    fn extract(&self, _path: &str) -> Result<ExtractedMetadata, PortError> {
        Ok(ExtractedMetadata {
            title: Some(self.0.title.to_string()),
            authors: vec![self.0.author.to_string()],
            identifiers: Vec::new(),
            language: Some("pt".to_string()),
            year: Some(self.0.year),
            pages: Some(self.0.pages),
            format: Some("pdf".to_string()),
            drm: false,
        })
    }
}

/// Cria o acervo de exemplo no caminho padrão de `dirs` (que não pode existir).
pub fn synthetic_library(dirs: &AppDirs) -> Result<Library, AppError> {
    let library = Library::create(dirs, dirs.default_db())?;
    let originals = dirs.data.join("amostras");
    fs::create_dir_all(&originals).map_err(|_| AppError::Io)?;
    let mut favorites = Vec::new();
    for (index, item) in SAMPLES.iter().enumerate() {
        let path = originals.join(format!("amostra-{index:02}.pdf"));
        write_sample(&path, item.title)?;
        let result = library.import_file(&path, &FromSample(item), &[]);
        if result.status != ImportStatus::Added {
            return Err(AppError::Storage);
        }
        let id = library.snapshot()?.books[0].id;
        let repo = SqliteBookRepository::new(library.pool());
        repo.update_edition(
            id,
            &BookPatch {
                title: Some(item.title.to_string()),
                authors: Some(vec![item.author.to_string()]),
                pages: Some(item.pages),
                pub_year: Some(item.year),
                language: Some("pt".to_string()),
                tags: Some(item.tags.iter().map(|t| t.to_string()).collect()),
                description: Some(format!("Exemplo sintético de “{}”, usado só nas capturas e testes.", item.title)),
                ..Default::default()
            },
        )?;
        library.set_read(id, item.read)?;
        library.set_rating(id, item.rating)?;
        if item.favorite {
            favorites.push(id);
        }
    }
    let repo = SqliteBookRepository::new(library.pool());
    let collection = repo.create_collection("favoritos", None)?;
    repo.add_collection_items(collection.id, &favorites)?;
    Ok(library)
}

fn write_sample(path: &Path, title: &str) -> Result<(), AppError> {
    fs::write(path, format!("%PDF-1.4\n% amostra sintética: {title}\n%%EOF\n")).map_err(|_| AppError::Io)
}
