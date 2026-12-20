//! Snip index: HashMap documents + recency order + visible filter ids.

use std::collections::HashMap;
use std::sync::Arc;

use image::RgbaImage;
use uuid::Uuid;

use crate::cache::{PIXEL_BUDGET, PIXEL_MAX_ENTRIES, pixel_bytes};
use crate::doc::{Document, Feedback, ImageSlot};
use crate::store::{CivilDate, DateRange, SnipListItem};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DatePreset {
    All,
    Today,
    Last7Days,
    Last30Days,
}

impl DatePreset {
    pub fn to_range(self, today: CivilDate) -> DateRange {
        match self {
            Self::All => DateRange::default(),
            Self::Today => DateRange::last_n_days(today, 1),
            Self::Last7Days => DateRange::last_n_days(today, 7),
            Self::Last30Days => DateRange::last_n_days(today, 30),
        }
    }
}

pub const DATE_PRESETS: [(&str, &str, DatePreset); 4] = [
    ("date-all", "history.all", DatePreset::All),
    ("date-today", "history.today", DatePreset::Today),
    ("date-7d", "history.days_7", DatePreset::Last7Days),
    ("date-30d", "history.days_30", DatePreset::Last30Days),
];

pub struct Library {
    docs: HashMap<Uuid, Document>,
    order: Vec<Uuid>,
    marked: [usize; 2],
    visible_ids: Arc<[Uuid]>,
    selected: Option<Uuid>,
    date_preset: DatePreset,
    loaded_lru: Vec<Uuid>,
}

impl Library {
    pub fn new() -> Self {
        Self {
            docs: HashMap::new(),
            order: Vec::new(),
            marked: [0; 2],
            visible_ids: Arc::from([]),
            selected: None,
            date_preset: DatePreset::All,
            loaded_lru: Vec::new(),
        }
    }

    pub fn from_list(items: Vec<SnipListItem>) -> Self {
        let mut lib = Self::new();
        for item in items {
            let doc = Document::from_list_item(item);
            lib.order.push(doc.id);
            lib.add_doc(doc);
        }
        lib.selected = lib.order.first().copied();
        lib.visible_ids = Arc::from(lib.order.clone());
        lib
    }

    pub fn get(&self, id: Uuid) -> Option<&Document> {
        self.docs.get(&id)
    }

    pub fn get_mut(&mut self, id: Uuid) -> Option<&mut Document> {
        self.docs.get_mut(&id)
    }

    pub fn selected(&self) -> Option<Uuid> {
        self.selected
    }

    pub fn selected_doc(&self) -> Option<&Document> {
        self.selected.and_then(|id| self.docs.get(&id))
    }

    pub fn visible_ids(&self) -> &[Uuid] {
        &self.visible_ids
    }

    pub fn visible_snapshot(&self) -> Arc<[Uuid]> {
        self.visible_ids.clone()
    }

    pub fn visible_len(&self) -> usize {
        self.visible_ids.len()
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn date_preset(&self) -> DatePreset {
        self.date_preset
    }

    pub fn is_empty(&self) -> bool {
        self.docs.is_empty()
    }

    fn add_doc(&mut self, doc: Document) {
        if let Some(mark) = doc.feedback {
            self.marked[mark as usize] += 1;
        }
        self.docs.insert(doc.id, doc);
    }

    pub fn set_feedback(&mut self, id: Uuid, feedback: Option<Feedback>) {
        let doc = self.docs.get_mut(&id).unwrap();
        if let Some(old) = doc.feedback {
            self.marked[old as usize] -= 1;
        }
        if let Some(new) = feedback {
            self.marked[new as usize] += 1;
        }
        doc.feedback = feedback;
    }

    pub fn feedback_counts(&self) -> (usize, usize, usize) {
        let wrong = self.marked[Feedback::Bad as usize];
        let correct = self.marked[Feedback::Good as usize];
        (wrong, correct, self.len() - wrong - correct)
    }

    pub fn insert_newest(&mut self, doc: Document) {
        let id = doc.id;
        self.add_doc(doc);
        self.order.insert(0, id);
        self.selected = Some(id);
        if !self.visible_ids.contains(&id) {
            let mut visible = Vec::with_capacity(self.visible_ids.len() + 1);
            visible.push(id);
            visible.extend_from_slice(&self.visible_ids);
            self.visible_ids = Arc::from(visible);
        }
        self.touch_lru(id);
    }

    /// Remove a snip while keeping enough state to restore it from an Undo toast.
    pub fn remove_snapshot(&mut self, id: Uuid) -> Option<(Document, usize)> {
        let index = self.order.iter().position(|x| *x == id)?;
        let doc = self.docs.remove(&id)?;
        if let Some(mark) = doc.feedback {
            self.marked[mark as usize] -= 1;
        }
        self.order.remove(index);
        self.visible_ids = Arc::from(
            self.visible_ids
                .iter()
                .copied()
                .filter(|x| *x != id)
                .collect::<Vec<_>>(),
        );
        self.loaded_lru.retain(|x| *x != id);
        self.selected = self.visible_ids.first().copied();
        // New arrivals are prepended while Undo is available.
        Some((doc, self.order.len() - index))
    }

    pub fn restore_snapshot(&mut self, doc: Document, older: usize) {
        let id = doc.id;
        let index = self.order.len().saturating_sub(older);
        self.order.insert(index, id);
        self.add_doc(doc);
        let mut visible: std::collections::HashSet<_> = self.visible_ids.iter().copied().collect();
        visible.insert(id);
        self.visible_ids = self
            .order
            .iter()
            .copied()
            .filter(|v| visible.contains(v))
            .collect();
        self.selected = Some(id);
        self.touch_lru(id);
    }

    pub fn iter_all(&self) -> impl Iterator<Item = &Document> {
        self.order.iter().filter_map(|id| self.docs.get(id))
    }

    pub fn gpu_full_ids(&self) -> Vec<Uuid> {
        let mut ids = self.loaded_lru.clone();
        if let Some(sel) = self.selected
            && !ids.contains(&sel)
        {
            ids.push(sel);
        }
        ids
    }

    pub fn touch_lru(&mut self, id: Uuid) {
        if !self
            .docs
            .get(&id)
            .is_some_and(|d| matches!(d.image, ImageSlot::Loaded(_)))
        {
            return;
        }
        self.loaded_lru.retain(|x| *x != id);
        self.loaded_lru.push(id);
        loop {
            let (loaded_n, bytes) = self
                .loaded_lru
                .iter()
                .filter_map(|x| self.docs.get(x)?.image.pixels())
                .fold((0usize, 0u64), |(n, bytes), pixels| {
                    (n + 1, bytes.saturating_add(pixel_bytes(pixels)))
                });
            let over_n = loaded_n > PIXEL_MAX_ENTRIES;
            let over_b = bytes > PIXEL_BUDGET;
            if !over_n && !over_b {
                break;
            }
            let Some(pos) = self.loaded_lru.iter().position(|x| {
                Some(*x) != self.selected
                    && self.docs.get(x).is_some_and(|d| {
                        d.is_persisted() && matches!(d.image, ImageSlot::Loaded(_))
                    })
            }) else {
                break;
            };
            let evict = self.loaded_lru.remove(pos);
            if let Some(doc) = self.docs.get_mut(&evict)
                && doc.is_persisted()
                && matches!(doc.image, ImageSlot::Loaded(_))
            {
                doc.image = ImageSlot::OnDisk;
            }
        }
    }

    pub fn pixels(&self, id: Uuid) -> Option<Arc<RgbaImage>> {
        self.docs.get(&id).and_then(|d| d.image.pixels().cloned())
    }

    pub fn release_persisted_images(&mut self) {
        for doc in self.docs.values_mut() {
            if doc.is_persisted() && matches!(doc.image, ImageSlot::Loaded(_)) {
                doc.image = ImageSlot::OnDisk;
            }
        }
        self.loaded_lru.clear();
    }

    /// Returns true when the selected id changed.
    pub fn select(&mut self, id: Uuid) -> bool {
        if self.selected == Some(id) || !self.docs.contains_key(&id) {
            return false;
        }
        self.selected = Some(id);
        self.touch_lru(id);
        true
    }

    /// Replace the filtered id list. If the current selection is not visible,
    /// select the first visible id. Returns true when selection changed.
    pub fn set_visible(&mut self, mut ids: Vec<Uuid>) -> bool {
        // A pending deletion still exists in SQLite until its Undo toast closes.
        ids.retain(|id| self.docs.contains_key(id));
        self.visible_ids = Arc::from(ids);
        let next = if self.selected.is_some_and(|s| self.visible_ids.contains(&s)) {
            self.selected
        } else {
            self.visible_ids.first().copied()
        };
        let changed = next != self.selected;
        self.selected = next;
        changed
    }

    pub fn set_date_preset(&mut self, preset: DatePreset) -> bool {
        if self.date_preset == preset {
            return false;
        }
        self.date_preset = preset;
        true
    }

    pub fn clear(&mut self) {
        self.docs.clear();
        self.marked = [0; 2];
        self.order.clear();
        self.visible_ids = Arc::from([]);
        self.selected = None;
        self.loaded_lru.clear();
    }
}

pub fn merge_visible(inflight_hits: Vec<Uuid>, mut persisted: Vec<Uuid>) -> Vec<Uuid> {
    let inflight_set: std::collections::HashSet<Uuid> = inflight_hits.iter().copied().collect();
    persisted.retain(|id| !inflight_set.contains(id));
    let mut out = inflight_hits;
    out.append(&mut persisted);
    out
}

impl Default for Library {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use image::RgbaImage;

    #[test]
    fn hashmap_survives_delete_without_index_shift() {
        let mut lib = Library::new();
        let a = Document::pending(Arc::new(RgbaImage::new(4, 4)));
        let b = Document::pending(Arc::new(RgbaImage::new(4, 4)));
        let id_a = a.id;
        let id_b = b.id;
        lib.insert_newest(a);
        lib.insert_newest(b);
        assert_eq!(lib.order[0], id_b);
        lib.remove_snapshot(id_b).unwrap();
        assert_eq!(lib.get(id_a).map(|d| d.id), Some(id_a));
        assert_eq!(lib.order, vec![id_a]);
        assert!(lib.pixels(id_a).is_some());
        assert_eq!(lib.visible_ids.len(), 1);
    }

    #[test]
    fn set_visible_moves_selection_when_filtered_out() {
        let mut lib = Library::new();
        let a = Document::pending(Arc::new(RgbaImage::new(4, 4)));
        let b = Document::pending(Arc::new(RgbaImage::new(4, 4)));
        let id_a = a.id;
        let id_b = b.id;
        lib.insert_newest(a);
        lib.insert_newest(b); // selected = b
        assert_eq!(lib.selected(), Some(id_b));
        let changed = lib.set_visible(vec![id_a]);
        assert!(changed);
        assert_eq!(lib.selected(), Some(id_a));
    }

    #[test]
    fn select_reports_change_only() {
        let mut lib = Library::new();
        let a = Document::pending(Arc::new(RgbaImage::new(4, 4)));
        let b = Document::pending(Arc::new(RgbaImage::new(4, 4)));
        let id_a = a.id;
        let id_b = b.id;
        lib.insert_newest(a);
        lib.insert_newest(b);
        assert_eq!(lib.selected(), Some(id_b));
        assert!(
            !lib.select(id_b),
            "re-selecting the current id is not a selection change"
        );
        assert!(lib.select(id_a));
        assert_eq!(lib.selected(), Some(id_a));
        assert!(!lib.select(id_a));
        assert!(!lib.select(Uuid::nil()));
        assert_eq!(lib.selected(), Some(id_a));
    }

    #[test]
    fn set_visible_reports_selection_change_only() {
        let mut lib = Library::new();
        assert!(
            !lib.set_visible(Vec::new()),
            "None → empty must not look like a selection change"
        );
        assert_eq!(lib.selected(), None);

        let a = Document::pending(Arc::new(RgbaImage::new(4, 4)));
        let b = Document::pending(Arc::new(RgbaImage::new(4, 4)));
        let id_a = a.id;
        let id_b = b.id;
        lib.insert_newest(a);
        lib.insert_newest(b);
        assert_eq!(lib.selected(), Some(id_b));
        assert!(
            !lib.set_visible(vec![id_b, id_a]),
            "keeping the current id is not a selection change"
        );
        assert_eq!(lib.selected(), Some(id_b));
        assert!(lib.set_visible(Vec::new()));
        assert_eq!(lib.selected(), None);
        assert!(!lib.set_visible(Vec::new()));
    }

    #[test]
    fn merge_visible_puts_inflight_first_without_dup() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        let out = merge_visible(vec![a], vec![a, b, c]);
        assert_eq!(out, vec![a, b, c]);
    }

    #[test]
    fn clear_resets_docs_and_keeps_date_preset() {
        let mut lib = Library::new();
        lib.set_date_preset(DatePreset::Last7Days);
        lib.insert_newest(Document::pending(Arc::new(RgbaImage::new(4, 4))));
        lib.clear();
        assert!(lib.is_empty());
        assert_eq!(lib.selected(), None);
        assert!(lib.visible_ids.is_empty());
        assert_eq!(lib.date_preset(), DatePreset::Last7Days);
    }

    #[test]
    fn restore_snapshot_returns_doc_to_its_original_position() {
        let mut lib = Library::new();
        let a = Document::pending(Arc::new(RgbaImage::new(4, 4)));
        let b = Document::pending(Arc::new(RgbaImage::new(4, 4)));
        let c = Document::pending(Arc::new(RgbaImage::new(4, 4)));
        let id_a = a.id;
        let id_b = b.id;
        let id_c = c.id;
        lib.insert_newest(a);
        lib.insert_newest(b);
        lib.insert_newest(c);
        let (removed, index) = lib.remove_snapshot(id_b).unwrap();
        assert_eq!(index, 1);
        assert!(lib.get(id_b).is_none());
        assert_eq!(lib.visible_ids(), &[id_c, id_a]);
        lib.set_visible(vec![id_c, id_b, id_a]);
        assert_eq!(lib.visible_ids(), &[id_c, id_a]);
        let new = Document::pending(Arc::new(RgbaImage::new(4, 4)));
        let new_id = new.id;
        lib.insert_newest(new);
        lib.restore_snapshot(removed, index);
        assert_eq!(lib.visible_ids(), &[new_id, id_c, id_b, id_a]);
        assert_eq!(lib.selected(), Some(id_b));
        assert!(lib.get(id_b).is_some());
    }

    #[test]
    fn feedback_counts_follow_rating_changes_delete_undo_and_wipe() {
        let mut lib = Library::new();
        let doc = Document::pending(Arc::new(RgbaImage::new(4, 4)));
        let id = doc.id;
        lib.insert_newest(doc);
        assert_eq!(lib.feedback_counts(), (0, 0, 1));
        lib.set_feedback(id, Some(Feedback::Good));
        assert_eq!(lib.feedback_counts(), (0, 1, 0));
        lib.set_feedback(id, None);
        assert_eq!(lib.feedback_counts(), (0, 0, 1));
        lib.set_feedback(id, Some(Feedback::Good));
        lib.set_feedback(id, Some(Feedback::Bad));
        let (doc, older) = lib.remove_snapshot(id).unwrap();
        assert_eq!(lib.feedback_counts(), (0, 0, 0));
        lib.restore_snapshot(doc, older);
        assert_eq!(lib.feedback_counts(), (1, 0, 0));
        lib.clear();
        assert_eq!(lib.feedback_counts(), (0, 0, 0));
    }

    #[test]
    fn hidden_release_keeps_unsaved_pixels() {
        let mut lib = Library::new();
        let mut stored = Document::pending(Arc::new(RgbaImage::new(4, 4)));
        stored.persist = crate::doc::PersistState::Stored;
        let stored_id = stored.id;
        let pending = Document::pending(Arc::new(RgbaImage::new(4, 4)));
        let pending_id = pending.id;
        lib.insert_newest(stored);
        lib.insert_newest(pending);

        lib.release_persisted_images();

        assert!(matches!(
            lib.get(stored_id).unwrap().image,
            ImageSlot::OnDisk
        ));
        assert!(lib.get(pending_id).unwrap().image.pixels().is_some());
    }
}
