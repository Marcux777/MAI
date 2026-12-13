use crate::{AppError, Library};
pub use db::Removed;
use mai_db::trash as db;
impl Library {
    pub fn trash(&self) -> Result<Vec<Removed>, AppError> {
        self.pool().read(db::list).map_err(Into::into)
    }
    pub fn active(&self, id: i64) -> Result<bool, AppError> {
        self.pool().read(|c| db::active(c, id)).map_err(Into::into)
    }
    pub fn discard(&self, id: i64) -> Result<(), AppError> {
        let ticket = uuid::Uuid::new_v4().to_string();
        self.trash_change(|| self.pool().write_immediate(|c| db::discard(c, id, &ticket)))
    }
    pub fn restore_entry(&self, item: &Removed) -> Result<(), AppError> {
        self.trash_change(|| self.pool().write_immediate(|c| db::resolve(c, item, false)))
    }
    pub fn purge_entry(&self, item: &Removed) -> Result<(), AppError> {
        self.trash_change(|| self.pool().write_immediate(|c| db::resolve(c, item, true)))
    }
    fn trash_change(
        &self,
        change: impl FnOnce() -> Result<(), mai_core::ports::PortError>,
    ) -> Result<(), AppError> {
        let _gate = self.visibility.write().map_err(|_| AppError::Storage)?;
        let _guard = self.op_lock.acquire_blocking();
        change().map_err(|e| match e {
            mai_core::ports::PortError::Conflict(_) => {
                AppError::BookInput("Conclua a organização antes de alterar a lixeira.")
            }
            other => other.into(),
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::text_query::Filters;
    #[test]
    fn trash_hides_restores_and_requires_a_current_ticket() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let dirs = crate::AppDirs {
            home: home.clone(),
            config: home.join("config"),
            data: home.join("data"),
        };
        let lib = Library::create(&dirs, dirs.default_db()).unwrap();
        let input = home.join("Recuperação.txt");
        std::fs::write(&input, "Uma evidência").unwrap();
        lib.import_selected_file(&input, &crate::local_extractor(), &[]);
        let s = lib
            .pool()
            .read(mai_db::fulltext::sources)
            .unwrap()
            .remove(0);
        let id = s.edition;
        lib.update_text_index(|_, _| {}).unwrap();
        let q = Filters {
            query: "evidência".into(),
            ..Default::default()
        };
        lib.change_note(id, None, Some("Comentário")).unwrap();
        lib.create_shelf("Ler", None).unwrap();
        let shelf = lib.shelf_choices(None).unwrap()[0].id;
        lib.change_book_shelves(id, &[(shelf, true)]).unwrap();
        lib.discard(id).unwrap();
        assert!(lib.discard(id).is_err());
        let snapshot = lib.snapshot().unwrap();
        assert_eq!(snapshot.stats.edition_count, 0);
        assert!(snapshot.books.is_empty() && snapshot.collections[0].books.is_empty());
        assert!(lib.search("Recuperação").unwrap().is_empty());
        assert!(lib.detail(id).is_err());
        assert_eq!(lib.search_text(&q, 0, true).unwrap().total, 0);
        let item = lib.trash().unwrap().remove(0);
        lib.restore_entry(&item).unwrap();
        assert_eq!(lib.private_notes(id).unwrap().len(), 1);
        assert_eq!(lib.search_text(&q, 0, true).unwrap().total, 1);
        assert_eq!(lib.snapshot().unwrap().collections[0].books, [id]);
        lib.discard(id).unwrap();
        assert!(lib.purge_entry(&item).is_err());
        lib.purge_entry(&lib.trash().unwrap()[0]).unwrap();
        assert!(lib.trash().unwrap().is_empty() && !lib.active(id).unwrap());
        assert!(std::path::Path::new(&s.path).is_file() && input.is_file());
    }
}
