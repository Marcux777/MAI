use crate::{AppError, Library};
pub use mai_db::graph::{Edge, RELATIONS_PAGE};
pub const KINDS: [&str; 5] = ["cita", "contesta", "usa", "melhora", "reproduz"];
impl Library {
    pub fn similar(&self, id: i64) -> Result<mai_core::similarity::Results, AppError> {
        let corpus = self.pool().read(mai_db::graph::corpus)?;
        mai_core::similarity::similar(&corpus, id).map_err(AppError::BookInput)
    }
    pub fn link_evidence(
        &self,
        source: i64,
        target: i64,
        note: &str,
        kind: &str,
        agent: bool,
    ) -> Result<(), AppError> {
        if source <= 0
            || target <= 0
            || source == target
            || !KINDS.contains(&kind)
            || uuid::Uuid::parse_str(note).is_err()
        {
            return Err(AppError::BookInput(
                "Confira a origem, a evidência, a relação e o destino.",
            ));
        }
        if !self.pool().write_immediate(|c| {
            mai_db::graph::link(
                c,
                source,
                target,
                note,
                kind,
                if agent { "agent" } else { "user" },
            )
        })? {
            return Err(AppError::BookInput(
                "Relação já registrada ou evidência e destino indisponíveis.",
            ));
        }
        Ok(())
    }
    fn validate_relations(&self, id: i64, offset: usize) -> Result<(), AppError> {
        if offset > i64::MAX as usize || !self.active(id)? {
            return Err(AppError::NotFound);
        }
        Ok(())
    }
    pub fn relation_page(&self, id: i64, offset: usize) -> Result<(Vec<Edge>, bool), AppError> {
        self.validate_relations(id, offset)?;
        self.pool()
            .read(|c| mai_db::graph::edge_page(c, id, offset))
            .map_err(Into::into)
    }
    pub fn relations(&self, id: i64, offset: usize) -> Result<Vec<Edge>, AppError> {
        self.validate_relations(id, offset)?;
        self.pool()
            .read(|c| mai_db::graph::edges(c, id, offset))
            .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::annotations::Selection;
    #[test]
    fn directed_relations_follow_merge_and_evidence() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let dirs = crate::AppDirs {
            home: home.clone(),
            config: home.join("config"),
            data: home.join("data"),
        };
        let lib = Library::create(&dirs, dirs.default_db()).unwrap();
        for name in ["Origem", "Destino", "Outro"] {
            let path = home.join(format!("{name}.txt"));
            std::fs::write(&path, name).unwrap();
            lib.import_selected_file(&path, &crate::local_extractor(), &[]);
        }
        let sources = lib.pool().read(mai_db::fulltext::sources).unwrap();
        let (from, to, other) = (sources[0].edition, sources[1].edition, sources[2].edition);
        let change = |id, title: &str| {
            let revision = lib.bibliography(id).unwrap().revision;
            lib.edit_bibliography(
                id,
                &revision,
                &[("title".to_string(), title.to_string())].into(),
            )
            .unwrap();
        };
        let revision = lib.bibliography(to).unwrap().revision;
        let summary = format!("{} oculto", "á".repeat(2048));
        lib.edit_bibliography(to, &revision, &[("abstract".to_string(), summary)].into())
            .unwrap();
        let records = lib.pool().read(mai_db::graph::corpus).unwrap();
        assert_eq!(
            records.iter().find(|r| r.id == to).unwrap().summary,
            "á".repeat(2048)
        );
        change(to, "Origem");
        assert_eq!(lib.similar(from).unwrap().neighbors[0].edition_id, to);
        lib.discard(to).unwrap();
        assert!(lib.similar(from).unwrap().neighbors.is_empty());
        lib.restore_entry(&lib.trash().unwrap()[0]).unwrap();
        change(to, "Destino");
        assert!(lib.similar(from).unwrap().neighbors.is_empty());
        let doc = lib.document(from, sources[0].id).unwrap();
        let sel = Selection {
            unit: 1,
            start_byte: 0,
            quote: "Origem".into(),
            color: "blue".into(),
            field: "Nota".into(),
            comment: String::new(),
        };
        let id = lib.annotate(&doc, &sel, false).unwrap();
        let link = |a, b| lib.link_evidence(a, b, &id, "cita", false);
        assert!(link(from, from).is_err() && link(to, from).is_err());
        link(from, to).unwrap();
        assert!(link(from, to).is_err());
        assert_eq!(lib.relations(to, 0).unwrap()[0].source, from);
        lib.discard(to).unwrap();
        assert!(lib.relations(from, 0).unwrap().is_empty());
        lib.restore_entry(&lib.trash().unwrap()[0]).unwrap();
        lib.pool()
            .write_immediate(|c| mai_db::books::merge_editions_tx(c, other, to))
            .unwrap();
        assert_eq!(lib.relations(from, 0).unwrap()[0].target, other);
        // Uma página cheia só tem continuação se houver mais um vínculo ativo.
        for i in 0..RELATIONS_PAGE {
            let target = lib.register_book(crate::BookDraft {
                title: format!("Referência {i}"),
                ..Default::default()
            }).unwrap();
            link(from, target).unwrap();
        }
        let (first, more) = lib.relation_page(from, 0).unwrap();
        assert!(more);
        assert_eq!(first.len(), RELATIONS_PAGE);
        assert_eq!(lib.relations(from, 0).unwrap().len(), RELATIONS_PAGE);
        let (last, more) = lib.relation_page(from, RELATIONS_PAGE).unwrap();
        assert!(!more);
        assert_eq!(last.len(), 1);
        assert_eq!(lib.relation_page(last[0].target, 0).unwrap().0[0].source, from);
        lib.discard(last[0].target).unwrap();
        let (page, more) = lib.relation_page(from, 0).unwrap();
        assert!(!more);
        assert_eq!(page.len(), RELATIONS_PAGE);
        let note = lib.evidence(&[from], "", 0).unwrap().remove(0);
        lib.revise_annotation(&note, None).unwrap();
        assert!(lib.relations(other, 0).unwrap().is_empty());
        assert!(lib.relation_page(from, 0).unwrap().0.is_empty());
    }
}
