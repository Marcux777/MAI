//! Casos de uso de RF-PRG-01. A escrita usa a transação do pool e a validação pura do domínio.
use crate::{AppError, Library};
use mai_core::reading::Reading;

impl Library {
    fn set_reading_date(&self, edition_id: i64, number: i32, field: mai_db::reading::ReadingDateField, date: Option<&str>) -> Result<(), AppError> {
        self.pool().write_immediate(|conn| mai_db::reading::set_date_conn(conn, edition_id, number, field, date))
            .map_err(|error| match error {
                mai_core::ports::PortError::InvalidInput(_) => AppError::InvalidReadingDate,
                other => AppError::from(other),
            })?;
        Ok(())
    }

    pub fn set_reading_start(&self, edition_id: i64, number: i32, date: Option<&str>) -> Result<(), AppError> {
        self.set_reading_date(edition_id, number, mai_db::reading::ReadingDateField::Started, date)
    }

    pub fn set_reading_finish(&self, edition_id: i64, number: i32, date: Option<&str>) -> Result<(), AppError> {
        self.set_reading_date(edition_id, number, mai_db::reading::ReadingDateField::Finished, date)
    }

    pub fn readings(&self, edition_id: i64) -> Result<Vec<Reading>, AppError> {
        Ok(self
            .pool()
            .read(|conn| mai_db::reading::readings_for_edition_conn(conn, edition_id))?)
    }

    pub fn reading(&self, edition_id: i64, number: i32) -> Result<Reading, AppError> {
        Ok(self
            .pool()
            .read(|conn| mai_db::reading::reading_conn(conn, edition_id, number))?)
    }

    /// Page/percentage/clear share one contract; invalid combinations are rejected by the domain.
    pub fn set_reading_progress(
        &self,
        edition_id: i64,
        number: i32,
        page: Option<i32>,
        percentage: Option<i32>,
    ) -> Result<(), AppError> {
        self.pool().write_immediate(|conn| {
            mai_db::reading::set_progress_conn(conn, edition_id, number, page, percentage)
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mai_core::{ports::PortError, progress::ProgressError, reading::ReadingStatus};
    use std::os::unix::fs::DirBuilderExt;

    #[test]
    fn preliminary_real_column_requires_authorization_and_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&home)
            .unwrap();
        let dirs = crate::AppDirs {
            config: home.join("config"),
            data: home.join("data"),
            home,
        };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let id = library
            .register_book(crate::BookDraft {
                title: "Legacy progress".into(),
                ..Default::default()
            })
            .unwrap();
        let config = library.config().clone();
        // Apenas este catálogo sintético é alterado para reproduzir a versão preliminar.
        library.pool().write_immediate(|conn| {
            let ddl: String = conn.query_row("SELECT sql FROM sqlite_master WHERE name='reading'", [], |r| r.get(0))
                .map_err(|e| PortError::Storage(e.to_string()))?;
            let old = ddl.replace("progress_percentage INTEGER", "progress_percentage REAL")
                .replace("typeof(progress_percentage) = 'integer' AND ", "");
            conn.execute_batch(&format!("DROP TABLE reading; {old};"))
                .map_err(|e| PortError::Storage(e.to_string()))?;
            conn.execute("INSERT INTO reading(edition_id,number,status,progress_percentage) VALUES(?1,1,'paused',50.0)", [id])
                .map_err(|e| PortError::Storage(e.to_string()))?;
            Ok(())
        }).unwrap();
        drop(library);
        let before = std::fs::read(&config.db_path).unwrap();
        assert!(matches!(
            Library::open(&dirs, config.clone()),
            Err(AppError::Catalog("db_upgrade_requires_authorization"))
        ));
        let plan = Library::upgrade_plan(&config).unwrap().unwrap();
        assert_eq!(std::fs::read(&config.db_path).unwrap(), before);
        let (library, backup) =
            Library::open_upgrading(&dirs, config.clone(), &plan, &dirs.default_backups()).unwrap();
        assert!(backup.is_file());
        assert_eq!(
            library.reading(id, 1).unwrap().progress_percentage,
            Some(50)
        );
        drop(library);
        assert_eq!(Library::upgrade_plan(&config), Ok(None));
        assert!(std::fs::metadata(&backup).unwrap().len() > 0);
    }

    #[test]
    fn service_uses_current_total_and_survives_reopening() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&home)
            .unwrap();
        let dirs = crate::AppDirs {
            config: home.join("config"),
            data: home.join("data"),
            home,
        };
        let library = Library::create(&dirs, dirs.default_db()).unwrap();
        let id = library
            .register_book(crate::BookDraft {
                title: "Progress test".into(),
                pages: Some(100),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(
            library.set_reading_progress(id, 1, Some(10), None),
            Err(AppError::NotFound)
        );
        library
            .set_reading_status(id, ReadingStatus::Paused)
            .unwrap();
        library.set_reading_progress(id, 1, Some(80), None).unwrap();
        assert_eq!(
            library.set_reading_progress(id, 1, Some(101), None),
            Err(AppError::Progress(ProgressError::BeyondTotal))
        );
        library
            .pool()
            .write_immediate(|conn| {
                conn.execute("UPDATE edition SET pages=50 WHERE id=?1", [id])
                    .map_err(|e| PortError::Storage(e.to_string()))?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            library.set_reading_progress(id, 1, Some(80), None),
            Err(AppError::Progress(ProgressError::BeyondTotal))
        );
        library.set_reading_progress(id, 1, None, Some(0)).unwrap();
        let config = library.config().clone();
        drop(library);
        let library = Library::open(&dirs, config).unwrap();
        let r = library.reading(id, 1).unwrap();
        assert_eq!(
            (r.current_page, r.progress_percentage, r.status),
            (None, Some(0), ReadingStatus::Paused)
        );
        library.set_reading_progress(id, 1, None, None).unwrap();
        assert_eq!(library.reading(id, 1).unwrap().progress_percentage, None);
    }
}
