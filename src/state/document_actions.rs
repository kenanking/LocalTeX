use gpui::{App, AppContext, ClipboardItem, Context};
use uuid::Uuid;

use crate::doc::{DocStatus, Feedback, PersistState, SnipKind};
use crate::export::CopyKind;
use crate::i18n::t;
use crate::identity::APP_SLUG;

use super::{AppState, IntakeWork};

impl AppState {
    pub fn copy_selected(&mut self, cx: &mut App) -> Option<(Uuid, CopyKind)> {
        let doc = self.selected_doc()?;
        let id = doc.id;
        let snip = doc.snip_kind();
        let kind = if doc.source_pending || doc.source_error.is_some() {
            CopyKind::Markdown
        } else {
            self.prefs.copy_habit.resolve(snip)
        };
        let text = doc.text_for(kind, &self.prefs);
        if text.is_empty() {
            return None;
        }
        Self::write_clipboard(text, cx);
        self.record_copy_habit(snip, kind);
        Some((id, kind))
    }

    pub fn copy_chip_payload(&mut self, kind: CopyKind, text: String, cx: &mut App) {
        let Some(doc) = self.selected_doc() else {
            return;
        };
        let snip = doc.snip_kind();
        if text.is_empty() {
            return;
        }
        Self::write_clipboard(text, cx);
        self.record_copy_habit(snip, kind);
    }

    fn record_copy_habit(&mut self, snip: SnipKind, kind: CopyKind) {
        if self.prefs.copy_habit.remember(snip, kind) {
            self.persist_prefs();
        }
    }

    pub fn open_docx_selected(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.selected_doc() else {
            return;
        };
        if !doc.has_ready_blocks() || doc.source_pending || doc.source_error.is_some() {
            return;
        }
        let blocks = doc.blocks.clone();
        let id = doc.id;
        cx.spawn(async move |this, cx| {
            let built = cx
                .background_spawn(async move {
                    let bytes = crate::office::build_docx(&blocks)?;
                    let path = std::env::temp_dir().join(format!("{APP_SLUG}-{id}.docx"));
                    std::fs::write(&path, bytes)?;
                    anyhow::Ok(path)
                })
                .await;
            match built {
                Ok(path) => {
                    let _ = this.update(cx, |_, cx| {
                        cx.open_with_system(&path);
                    });
                }
                Err(err) => {
                    eprintln!("{APP_SLUG}: open docx: {err:#}");
                    let _ = this.update(cx, |this, cx| {
                        this.flash_error(t("err.open_word"), cx);
                    });
                }
            }
        })
        .detach();
    }

    fn write_clipboard(text: String, cx: &mut App) {
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub fn toggle_feedback(&mut self, id: Uuid, value: Feedback, cx: &mut Context<Self>) {
        let Some(doc) = self.library.get(id) else {
            return;
        };
        let next = (doc.feedback != Some(value)).then_some(value);
        if !matches!(doc.persist, PersistState::New)
            && let Some(writer) = self.store_writer()
            && let Err(err) = writer.set_feedback(id, next)
        {
            eprintln!("{APP_SLUG}: queue feedback {id}: {err:#}");
            self.flash_error(t("err.save_edits"), cx);
            return;
        }
        self.library.set_feedback(id, next);
        let message = match next {
            Some(Feedback::Good) => t("toast.rating_good"),
            Some(Feedback::Bad) => t("toast.rating_bad"),
            None => t("toast.rating_cleared"),
        };
        self.show_status_toast(message, cx);
    }

    pub fn feedback_counts(&self) -> (usize, usize, usize) {
        self.library.feedback_counts()
    }

    pub fn delete_selected(&mut self, cx: &mut Context<Self>) {
        if self.is_shutting_down() {
            return;
        }
        let Some(id) = self.library.selected() else {
            return;
        };
        let Some((doc, older)) = self.library.remove_snapshot(id) else {
            return;
        };
        self.ocr.remove(id);
        self.finish_intake_id(id, IntakeWork::Failed, cx);
        self.documents.drop_doc(id);
        if self.library.is_empty() {
            self.ocr.cancel_remaining();
        }
        if let Some(id) = self.library.selected() {
            self.ensure_detail(id, cx);
        }
        self.pump_ocr(cx);
        // Opening the new toast commits any previous deletion before we replace its snapshot.
        self.show_action_toast_undo_delete(cx);
        self.pending_delete = Some(super::PendingDelete { doc, older });
    }

    pub(super) fn undo_delete(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(mut pending) = self.pending_delete.take() else {
            return false;
        };
        let id = pending.doc.id;
        if pending.doc.source_pending
            && let Some(text) = pending.doc.raw_text.clone()
        {
            self.resume_source_parse(id, pending.doc.revision, text, cx);
        }
        let needs_insert = matches!(pending.doc.persist, PersistState::New);
        if matches!(pending.doc.status, DocStatus::Recognizing) && self.ocr.running() != Some(id) {
            pending.doc.status = DocStatus::Failed(t("err.ocr_interrupted"));
        }
        self.library.restore_snapshot(pending.doc, pending.older);
        if needs_insert {
            self.persist_ready(id, cx);
        }
        self.ensure_detail(id, cx);
        self.schedule_filter(cx);
        cx.notify();
        true
    }

    pub(super) fn flush_pending_delete(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.pending_delete.take()
            && let Some(writer) = self.store_writer()
            && let Err(err) = writer.delete(pending.doc.id)
        {
            eprintln!("{APP_SLUG}: queue delete snip: {err:#}");
            self.flash_error(t("err.delete_snip"), cx);
        }
    }

    pub fn wipe_library(&mut self, cx: &mut Context<Self>) {
        if self.is_shutting_down() {
            return;
        }
        self.dismiss_toast(cx);
        self.ocr.cancel_remaining();
        if let Some(id) = self.ocr.running() {
            self.ocr.remove(id);
        }
        self.intake = None;
        self.documents.clear_docs();
        self.search.bump();
        self.library.clear();
        if let Some(writer) = self.store_writer()
            && let Err(err) = writer.wipe()
        {
            eprintln!("{APP_SLUG}: queue wipe library: {err:#}");
            self.flash_error(t("err.clear_library"), cx);
        }
        cx.notify();
    }
}
