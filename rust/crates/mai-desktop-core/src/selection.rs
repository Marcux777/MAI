//! Seleção da Biblioteca para exportar `.bib` (DB-7). Os ids marcados sobrevivem à troca de filtro e de busca;
//! "Marcar todos" usa só o que o filtro e a busca mostram.

use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    active: bool,
    ids: BTreeSet<i64>,
    order: Vec<i64>,
}

impl Selection {
    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn start(&mut self) {
        self.active = true;
    }

    /// Sair do modo limpa a seleção.
    pub fn stop(&mut self) {
        self.active = false;
        self.ids.clear();
        self.order.clear();
    }

    /// Marca ou desmarca; devolve se ficou marcado.
    pub fn toggle(&mut self, id: i64) -> bool {
        let on = !self.contains(id);
        self.set(id, on);
        on
    }

    pub fn set(&mut self, id: i64, on: bool) {
        if on {
            if self.ids.insert(id) {
                self.order.push(id);
            }
        } else if self.ids.remove(&id) {
            self.order.retain(|&v| v != id);
        }
    }

    pub fn citation_order(&self) -> Vec<i64> {
        self.order.clone()
    }

    pub fn contains(&self, id: i64) -> bool {
        self.ids.contains(&id)
    }

    pub fn mark_all(&mut self, visible: impl IntoIterator<Item = i64>) {
        for id in visible { self.set(id, true); }
    }

    pub fn clear(&mut self) {
        self.ids.clear();
        self.order.clear();
    }

    /// Tira os ids que saíram do acervo (depois de reler o snapshot).
    pub fn prune(&mut self, existing: impl IntoIterator<Item = i64>) {
        let existing: BTreeSet<i64> = existing.into_iter().collect();
        self.ids.retain(|id| existing.contains(id));
        self.order.retain(|id| existing.contains(id));
    }

    pub fn ids(&self) -> Vec<i64> {
        self.ids.iter().copied().collect()
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn summary(&self) -> String {
        match self.ids.len() {
            0 => "Nenhum item marcado".into(),
            1 => "1 item marcado".into(),
            n => format!("{n} itens marcados"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn db7_selection_survives_filters_marks_visible_and_prunes() {
        let mut s = Selection::default();
        s.start();
        assert!(s.toggle(3));
        s.mark_all([1, 2]);
        assert_eq!(s.ids(), [1, 2, 3]);
        assert_eq!(s.citation_order(), [3, 1, 2]);
        assert!(!s.toggle(2));
        assert_eq!(s.summary(), "2 itens marcados");
        s.prune([1, 2, 4]);
        assert_eq!(s.ids(), [1]);
        assert_eq!(s.citation_order(), [1]);
        s.stop();
        assert!(!s.is_active() && s.is_empty());
    }
}
