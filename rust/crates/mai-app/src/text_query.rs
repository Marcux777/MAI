//! Filtros persistidos localmente e conferência das fontes ao apresentar resultados.
use crate::{fulltext::open, AppError, Library};
pub use db::{Filters, Hit};
use mai_db::{fulltext as index, text_query as db};
use std::collections::HashSet;
#[derive(Debug, serde::Serialize)]
pub struct Results {
    pub total: usize,
    pub hits: Vec<Hit>,
}

fn validate(q: &Filters) -> Result<(), AppError> {
    if !q.query.chars().any(char::is_alphanumeric)
        || [&q.query, &q.title, &q.author]
            .iter()
            .any(|s| s.chars().count() > 200 || s.chars().any(char::is_control))
        || (!q.kind.is_empty() && !mai_core::csl::CSL_TYPES.contains(&q.kind.as_str()))
        || q.year.is_some_and(|n| !(1..=9999).contains(&n))
        || q.unit.is_some_and(|n| !(1..=5000).contains(&n))
        || q.collection_id.is_some_and(|n| n <= 0)
    {
        return Err(AppError::BookInput(
            "Informe uma frase de até 200 caracteres e confira os filtros.",
        ));
    }
    Ok(())
}
impl Library {
    pub fn save_query(&self, name: &str, q: &Filters) -> Result<(), AppError> {
        validate(q)?;
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
            return Err(AppError::BookInput("Nome de pesquisa inválido."));
        }
        let json = serde_json::to_string(q).map_err(|_| AppError::Storage)?;
        if !self.pool().write_immediate(|c| db::save(c, name, &json))? {
            return Err(AppError::BookInput("Já existe uma pesquisa com esse nome."));
        }
        Ok(())
    }
    pub fn saved_queries(&self) -> Result<Vec<(String, Filters)>, AppError> {
        self.pool()
            .read(db::list)?
            .into_iter()
            .map(|(name, json)| {
                let q = serde_json::from_str(&json).map_err(|_| AppError::Storage)?;
                validate(&q)?;
                Ok((name, q))
            })
            .collect()
    }
    pub fn delete_query(&self, name: &str) -> Result<(), AppError> {
        self.pool()
            .write_immediate(|c| db::remove(c, name))
            .map_err(Into::into)
    }
    pub fn search_text(
        &self,
        q: &Filters,
        offset: usize,
        verify_hash: bool,
    ) -> Result<Results, AppError> {
        validate(q)?;
        if offset > i64::MAX as usize {
            return Err(AppError::BookInput("Posição inválida."));
        }
        // Uma alteração em disco pode mudar a ordenação e a contagem. Repetir a consulta após retirar as páginas.
        for _ in 0..3 {
            let db::Matches {
                total,
                sources,
                hits,
            } = self.pool().read(|c| db::search(c, q, offset))?;
            let shown: HashSet<_> = hits.iter().map(|h| h.file_id).collect();
            let mut stale = false;
            for s in &sources {
                let stamp = s.stamp.as_deref().ok_or(AppError::Storage)?;
                let valid = open(self, s).is_ok_and(|(mut f, current)| {
                    current == stamp
                        && (!verify_hash
                            || !shown.contains(&s.id)
                            || (mai_runtime::fs_anchored::compute_sha256_file(&mut f)
                                .is_ok_and(|sha| sha == s.sha)
                                && open(self, s).is_ok_and(|(_, now)| now == stamp)))
                });
                if !valid {
                    self.pool()
                        .write_immediate(|c| index::forget(c, s.id, stamp))?;
                    stale = true;
                }
            }
            if !stale && self.pool().read(|c| db::current(c, &sources))? {
                return Ok(Results { total, hits });
            }
        }
        Err(AppError::BookInput("O índice mudou. Repita a busca."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_search_tracks_sources_and_filters() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let dirs = crate::AppDirs {
            home: home.clone(),
            config: home.join("config"),
            data: home.join("data"),
        };
        let lib = Library::create(&dirs, dirs.default_db()).unwrap();
        let mut q = Filters {
            query: "CIENCIA de dados".into(),
            ..Default::default()
        };
        lib.save_query("Trabalhos", &q).unwrap();
        assert!(lib.save_query("Trabalhos", &q).is_err());
        let config = lib.config().clone();
        drop(lib);
        let lib = Library::open(&dirs, config).unwrap();
        assert_eq!(lib.saved_queries().unwrap()[0].1, q);
        let input = home.join("teste.txt");
        std::fs::write(&input, "Ciência de dados e aprendizado. ".repeat(300)).unwrap();
        lib.import_selected_file(&input, &crate::local_extractor(), &[]);
        assert_eq!(lib.search_text(&q, 0, true).unwrap().total, 0);
        lib.update_text_index(|_, _| {}).unwrap();
        let hits = lib.search_text(&q, 0, true).unwrap();
        assert!(hits.total >= 2);
        let first = &hits.hits[0];
        assert!(first.excerpt.chars().count() <= 400);
        q.page_order = true;
        q.unit = Some(1);
        q.title = first.title.clone();
        assert_eq!(lib.search_text(&q, 0, false).unwrap().total, 1);
        assert!(lib.search_text(&q, 1, false).unwrap().hits.is_empty());
        lib.create_shelf("Estudos", None).unwrap();
        let id = lib.shelf_choices(None).unwrap()[0].id;
        q.collection_id = Some(id);
        assert_eq!(lib.search_text(&q, 0, false).unwrap().total, 0);
        lib.change_book_shelves(first.edition_id, &[(id, true)])
            .unwrap();
        assert_eq!(lib.search_text(&q, 0, false).unwrap().total, 1);
        q.author = "Ausente".into();
        assert_eq!(lib.search_text(&q, 0, false).unwrap().total, 0);
        q.author.clear();
        q.query = "dados\" OR \"aprendizado".into();
        assert_eq!(lib.search_text(&q, 0, false).unwrap().total, 0);
        let source = lib.pool().read(index::sources).unwrap().remove(0);
        std::fs::write(source.path, "outro conteúdo").unwrap();
        assert_eq!(
            lib.search_text(&lib.saved_queries().unwrap()[0].1, 20, true)
                .unwrap()
                .total,
            0
        );
        lib.delete_query("Trabalhos").unwrap();
        assert!(lib.saved_queries().unwrap().is_empty());
    }
}
