use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Result, ensure};
use chrono::{DateTime, Local, Utc};
use gpui::{AppContext, Context};
use serde::Serialize;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::{AppState, PersistenceState, ToastAction, ToastActionSpec};
use crate::doc::{ExportFmt, Feedback, SnipKind, snip_kind};
use crate::export::export_blocks;
use crate::i18n::t;
use crate::identity::APP_SLUG;
use crate::prefs::Prefs;
use crate::store::Store;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ExportScope {
    WrongSamples,
    AllSnips,
}

impl ExportScope {
    fn as_str(self) -> &'static str {
        match self {
            Self::WrongSamples => "wrong_samples",
            Self::AllSnips => "all_snips",
        }
    }
}

#[derive(Serialize)]
struct Manifest {
    schema: u32,
    app: &'static str,
    exported_at: String,
    scope: &'static str,
    count: usize,
    records: Vec<ManifestRecord>,
}

#[derive(Serialize)]
struct ManifestRecord {
    id: String,
    created_at: String,
    first_line: String,
    kind: &'static str,
    feedback: Option<Feedback>,
    files: [String; 4],
}

impl AppState {
    /// Ask for a destination with the native save dialog, then build the ZIP.
    pub fn prompt_export_dataset(&mut self, scope: ExportScope, cx: &mut Context<Self>) {
        if self.is_shutting_down() {
            return;
        }
        let (wrong, _, _) = self.feedback_counts();
        if scope == ExportScope::WrongSamples && wrong == 0 {
            return;
        }
        if self.store().is_none() {
            self.flash_error(t("err.export_no_store"), cx);
            return;
        }
        let stamp = Local::now().format("%Y-%m-%d");
        let default_name = match scope {
            ExportScope::WrongSamples => format!("localtex-wrong-samples-{stamp}.zip"),
            ExportScope::AllSnips => format!("localtex-all-snips-{stamp}.zip"),
        };
        cx.spawn(async move |this, cx| {
            let picked = rfd::AsyncFileDialog::new()
                .set_title(t("export.dialog_title"))
                .add_filter(t("export.zip_filter"), &["zip"])
                .set_file_name(default_name)
                .save_file()
                .await;
            let Some(handle) = picked else {
                return;
            };
            let path = handle.path().to_path_buf();
            let _ = this.update(cx, |this, cx| this.export_dataset_to(scope, path, cx));
        })
        .detach();
    }

    fn export_dataset_to(&mut self, scope: ExportScope, path: PathBuf, cx: &mut Context<Self>) {
        let PersistenceState::Ready { store, writer } = self.persistence.clone() else {
            return;
        };
        let (wrong, _, _) = self.feedback_counts();
        let count = match scope {
            ExportScope::WrongSamples => wrong,
            ExportScope::AllSnips => self.snip_count(),
        };
        if count == 0 {
            return;
        }
        let prefs = self.prefs.clone();
        let progress = if count == 1 {
            t("toast.exporting_one")
        } else {
            rust_i18n::t!("toast.exporting", n = count).into_owned()
        };
        let token = self.show_progress_toast(progress, cx);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    writer.flush()?;
                    build_dataset_zip(&store, scope, &prefs, &path)
                })
                .await;
            let _ = this.update(cx, |this, cx| match result {
                Ok((exported, path)) => {
                    let text = if exported == 1 {
                        t("toast.exported_one")
                    } else {
                        rust_i18n::t!("toast.exported", n = exported).into_owned()
                    };
                    let action = ToastActionSpec {
                        label: t("toast.open_folder"),
                        action: ToastAction::RevealPath(path),
                    };
                    this.complete_progress_toast(
                        token,
                        text,
                        Some(action),
                        Duration::from_secs(4),
                        cx,
                    );
                }
                Err(err) => {
                    eprintln!("{APP_SLUG}: export dataset: {err:#}");
                    this.cancel_progress_toast(token, cx);
                    this.flash_error(t("err.export_failed"), cx);
                }
            });
        })
        .detach();
    }
}

fn build_dataset_zip(
    store: &Store,
    scope: ExportScope,
    prefs: &Prefs,
    requested: &std::path::Path,
) -> Result<(usize, PathBuf)> {
    let items: Vec<_> = store
        .list()?
        .into_iter()
        .filter(|item| match scope {
            ExportScope::AllSnips => true,
            ExportScope::WrongSamples => item.feedback == Some(Feedback::Bad),
        })
        .collect();
    ensure!(!items.is_empty(), "no matching snips to export");

    let mut path = requested.to_owned();
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        path.set_extension("zip");
    }
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    let mut zip = ZipWriter::new(file.as_file_mut());
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644);
    let mut records = Vec::with_capacity(items.len());

    for item in items {
        let id = item.id;
        let (blocks, ocr_blocks) = store.load_block_pair(id)?;
        let source = store
            .load_source(id)?
            .unwrap_or_else(|| export_blocks(&blocks, ExportFmt::Markdown, prefs));
        let image = format!("images/{id}.png");
        let markdown = format!("source/{id}.md");
        let original = format!("ocr/{id}.json");
        let current = format!("blocks/{id}.json");

        zip.start_file(
            &image,
            options.compression_method(CompressionMethod::Stored),
        )?;
        std::io::copy(&mut File::open(store.png_path(id)?)?, &mut zip)?;
        zip.start_file(&markdown, options)?;
        zip.write_all(source.as_bytes())?;
        zip.start_file(&original, options)?;
        serde_json::to_writer_pretty(&mut zip, &ocr_blocks)?;
        zip.start_file(&current, options)?;
        serde_json::to_writer_pretty(&mut zip, &blocks)?;

        records.push(ManifestRecord {
            id: id.to_string(),
            created_at: DateTime::<Utc>::from(item.created_at).to_rfc3339(),
            first_line: item.first_line,
            kind: snip_kind_label(snip_kind(&blocks)),
            feedback: item.feedback,
            files: [image, markdown, original, current],
        });
    }

    let manifest = Manifest {
        schema: 1,
        app: APP_SLUG,
        exported_at: Local::now().to_rfc3339(),
        scope: scope.as_str(),
        count: records.len(),
        records,
    };
    zip.start_file("manifest.json", options)?;
    serde_json::to_writer_pretty(&mut zip, &manifest)?;
    zip.finish()?.sync_all()?;
    if path == requested {
        file.persist(&path)?;
    } else {
        // The dialog did not confirm overwriting the corrected filename.
        file.persist_noclobber(&path)?;
    }
    Ok((manifest.count, path))
}

fn snip_kind_label(kind: SnipKind) -> &'static str {
    match kind {
        SnipKind::Formula => "formula",
        SnipKind::Table => "table",
        SnipKind::Mixed => "mixed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{Block, BlockKind, DocStatus, Document, Rect};
    use image::RgbaImage;
    use std::io::Read;
    use std::sync::Arc;

    fn sample_doc(text: &str, feedback: Option<Feedback>) -> Document {
        let mut doc = Document::pending(Arc::new(RgbaImage::new(8, 8)));
        doc.blocks = vec![Block::new(
            BlockKind::Formula,
            Rect {
                x: 0,
                y: 0,
                w: 8,
                h: 8,
            },
            text,
        )];
        doc.ocr_blocks = doc.blocks.clone();
        doc.status = DocStatus::Ready;
        doc.feedback = feedback;
        doc
    }

    #[test]
    fn wrong_export_filters_and_contains_manifest() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().to_owned()).unwrap();
        let mut bad = sample_doc("original", Some(Feedback::Bad));
        bad.blocks[0].text = "edited".into();
        bad.raw_text = Some("edited source".into());
        store.insert_ready(&bad).unwrap();
        store
            .insert_ready(&sample_doc("good", Some(Feedback::Good)))
            .unwrap();

        let (count, path) = build_dataset_zip(
            &store,
            ExportScope::WrongSamples,
            &Prefs::default(),
            &root.path().join("wrong.txt"),
        )
        .unwrap();
        assert_eq!(count, 1);
        assert_eq!(path, root.path().join("wrong.zip"));
        let mut archive = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
        assert_eq!(archive.len(), 5);
        let manifest: serde_json::Value =
            serde_json::from_reader(archive.by_name("manifest.json").unwrap()).unwrap();
        assert_eq!(manifest["scope"], "wrong_samples");
        assert_eq!(manifest["count"], 1);
        let record = &manifest["records"][0];
        assert_eq!(record["id"], bad.id.to_string());
        assert_eq!(record["feedback"], "bad");
        for name in record["files"].as_array().unwrap() {
            assert!(archive.by_name(name.as_str().unwrap()).is_ok());
        }
        for (dir, expected) in [("blocks", "edited"), ("ocr", "original")] {
            let json = archive.by_name(&format!("{dir}/{}.json", bad.id)).unwrap();
            let blocks: Vec<Block> = serde_json::from_reader(json).unwrap();
            assert_eq!(blocks[0].text, expected);
        }
        let mut source = String::new();
        archive
            .by_name(&format!("source/{}.md", bad.id))
            .unwrap()
            .read_to_string(&mut source)
            .unwrap();
        assert_eq!(source, "edited source");
    }

    #[test]
    fn all_snips_export_preserves_existing_archive_on_failure() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::open(root.path().to_owned()).unwrap();
        let doc = sample_doc("unrated", None);
        store.insert_ready(&doc).unwrap();
        store
            .insert_ready(&sample_doc("good", Some(Feedback::Good)))
            .unwrap();
        let export = |name: &str| {
            build_dataset_zip(
                &store,
                ExportScope::AllSnips,
                &Prefs::default(),
                &root.path().join(name),
            )
        };
        let (count, path) = export("all.zip").unwrap();
        assert_eq!(count, 2);
        let before = std::fs::read(&path).unwrap();
        assert!(export("all.txt").is_err());
        std::fs::remove_file(store.png_path(doc.id).unwrap()).unwrap();
        assert!(export("all.zip").is_err());
        assert_eq!(std::fs::read(path).unwrap(), before);
    }
}
