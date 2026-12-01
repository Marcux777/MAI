use std::collections::{BTreeMap, BTreeSet};

use mai_core::ports::{BookRepository, PortError};
use mai_core::text::normalize;
use mai_db::{collections, SqliteBookRepository};

use crate::{AppError, Library};

pub struct ShelfChoice {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub contains_book: bool,
}

fn shelf_error(error: PortError) -> AppError {
    match error {
        PortError::InvalidInput(_) => AppError::ShelfNameRequired,
        PortError::Conflict(_) => AppError::ShelfNameTaken,
        PortError::NotFound(_) => AppError::ShelfMissing,
        other => other.into(),
    }
}

impl Library {
    pub fn shelf_choices(&self, edition_id: Option<i64>) -> Result<Vec<ShelfChoice>, AppError> {
        let (rows, membership) = self.pool().read(|conn| {
            let rows = collections::list_collections_conn(conn)?.items;
            let membership = edition_id.map(|id| collections::collection_ids_for_book_conn(conn, id))
                .transpose()?.unwrap_or_default().into_iter().collect::<BTreeSet<_>>();
            Ok((rows, membership))
        })?;
        let by_id: BTreeMap<_, _> = rows.iter().map(|row| (row.id, row)).collect();
        let mut list: Vec<_> = rows.iter().map(|row| {
            let mut parts = vec![row.name.as_str()];
            let mut seen = BTreeSet::from([row.id]);
            let mut parent = row.parent_id;
            while let Some(ancestor) = parent.filter(|id| seen.insert(*id)).and_then(|id| by_id.get(&id)) {
                parts.push(&ancestor.name);
                parent = ancestor.parent_id;
            }
            parts.reverse();
            ShelfChoice {
                id: row.id, name: row.name.clone(), path: parts.join(" › "),
                contains_book: membership.contains(&row.id),
            }
        }).collect();
        list.sort_by_cached_key(|shelf| (normalize(&shelf.path), shelf.id));
        Ok(list)
    }

    pub fn create_shelf(&self, name: &str, parent_id: Option<i64>) -> Result<(), AppError> {
        SqliteBookRepository::new(self.pool()).create_collection(name, parent_id).map(|_| ()).map_err(shelf_error)
    }

    pub fn rename_shelf(&self, id: i64, name: &str) -> Result<(), AppError> {
        SqliteBookRepository::new(self.pool()).rename_collection(id, name).map_err(shelf_error)
    }

    pub fn delete_shelf(&self, id: i64) -> Result<(), AppError> {
        SqliteBookRepository::new(self.pool()).delete_collection(id).map_err(shelf_error)?
            .then_some(()).ok_or(AppError::ShelfMissing)
    }

    /// Atualiza apenas os vínculos que a leitora alterou, numa única transação.
    pub fn change_book_shelves(&self, edition_id: i64, changes: &[(i64, bool)]) -> Result<(), AppError> {
        self.pool().write_immediate(|conn| {
            for &(shelf, add) in changes {
                if add {
                    collections::add_collection_items_tx(conn, shelf, &[edition_id])?;
                } else {
                    collections::remove_collection_items_tx(conn, shelf, &[edition_id])?;
                }
            }
            Ok(())
        }).map_err(shelf_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::DirBuilderExt;

    #[test]
    fn nested_shelves_share_a_book_and_deletion_only_removes_the_shelf_branch() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        std::fs::DirBuilder::new().mode(0o700).create(&home).unwrap();
        let dirs = crate::AppDirs { config: home.join("config"), data: home.join("data"), home };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let book = library.pool().write_immediate(|conn| {
            conn.execute_batch("INSERT INTO work(id,title) VALUES (1,'T'); INSERT INTO edition(id,work_id) VALUES (1,1);")
                .map_err(|error| PortError::Storage(error.to_string()))?;
            Ok(1)
        }).unwrap();
        library.create_shelf("Ficção", None).unwrap();
        let parent = library.shelf_choices(None).unwrap()[0].id;
        library.create_shelf("Fantasia", Some(parent)).unwrap();
        library.create_shelf("Favoritos", None).unwrap();
        let list = library.shelf_choices(None).unwrap();
        let child = list.iter().find(|s| s.path == "Ficção › Fantasia").unwrap().id;
        let other = list.iter().find(|s| s.path == "Favoritos").unwrap().id;
        assert_eq!(library.create_shelf("Fantasia", Some(parent)), Err(AppError::ShelfNameTaken));
        library.rename_shelf(child, "Aventura").unwrap();
        library.change_book_shelves(book, &[(child, true), (other, true)]).unwrap();
        let list = library.shelf_choices(Some(book)).unwrap();
        assert!(list.iter().any(|s| s.path == "Ficção › Aventura" && s.contains_book));
        assert!(list.iter().any(|s| s.id == other && s.contains_book));
        assert_eq!(library.change_book_shelves(book, &[(other, false), (-1, true)]), Err(AppError::ShelfMissing));
        assert!(library.shelf_choices(Some(book)).unwrap().iter().any(|s| s.id == other && s.contains_book));
        library.delete_shelf(parent).unwrap();
        let list = library.shelf_choices(Some(book)).unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].contains_book);
        assert!(library.detail(book).is_ok());
    }
}
