use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

use ksni::blocking::TrayMethods;

use crate::desktop::DesktopCmd;
use crate::i18n::t;
use crate::icon;
use crate::identity::{APP_NAME, APP_SLUG};

pub fn start_tray(tx: Sender<DesktopCmd>) {
    let tray = LocalTexTray { tx, update: None };
    match tray.spawn() {
        Ok(handle) => TRAY.with(|slot| *slot.borrow_mut() = Some(handle)),
        Err(err) => eprintln!("{APP_SLUG}: tray spawn: {err}"),
    }
}

thread_local! {
    static TRAY: RefCell<Option<ksni::blocking::Handle<LocalTexTray>>> = const { RefCell::new(None) };
}

pub fn refresh_tray(update: Option<String>) {
    TRAY.with(|slot| {
        if let Some(handle) = slot.borrow().as_ref() {
            handle.update(move |tray| tray.update = update);
        }
    });
}

struct LocalTexTray {
    tx: Sender<DesktopCmd>,
    update: Option<String>,
}

impl ksni::Tray for LocalTexTray {
    fn id(&self) -> String {
        APP_SLUG.into()
    }

    fn title(&self) -> String {
        APP_NAME.into()
    }

    fn icon_name(&self) -> String {
        crate::identity::APP_ID.into()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        [22, 32, 48]
            .into_iter()
            .map(|size| {
                let (width, height, data) = icon::argb_bytes(size);
                ksni::Icon {
                    width,
                    height,
                    data,
                }
            })
            .collect()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        send(&self.tx, DesktopCmd::Show);
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        let mut items = vec![
            StandardItem {
                label: t("tray.capture"),
                activate: Box::new(|this: &mut LocalTexTray| {
                    send(&this.tx, DesktopCmd::Capture);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: t("tray.show"),
                activate: Box::new(|this: &mut LocalTexTray| {
                    send(&this.tx, DesktopCmd::Show);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: t("tray.quit"),
                icon_name: "application-exit".into(),
                activate: Box::new(|this: &mut LocalTexTray| {
                    send(&this.tx, DesktopCmd::Quit);
                }),
                ..Default::default()
            }
            .into(),
        ];
        if let Some(label) = &self.update {
            items.insert(
                2,
                StandardItem {
                    label: label.clone(),
                    activate: Box::new(|this: &mut LocalTexTray| {
                        send(&this.tx, DesktopCmd::InstallUpdate);
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }
        items
    }
}

fn send(tx: &Sender<DesktopCmd>, cmd: DesktopCmd) {
    if let Err(err) = tx.send(cmd) {
        eprintln!("{APP_SLUG}: tray send: {err}");
    }
}

/// GPUI writes only text to X11. Keep the PNG connection alive because
/// dropping it stops the clipboard owner thread.
pub fn write_clipboard_png(png: Vec<u8>) -> anyhow::Result<()> {
    thread_local! {
        static CLIP: RefCell<Option<(x11_clipboard::Clipboard, x11_clipboard::Atom)>> =
            const { RefCell::new(None) };
    }
    CLIP.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            let clip = x11_clipboard::Clipboard::new()?;
            let atom = clip.setter.get_atom("image/png")?;
            *slot = Some((clip, atom));
        }
        let (clip, atom) = slot.as_ref().expect("clipboard");
        clip.store(clip.setter.atoms.clipboard, *atom, png)?;
        Ok(())
    })
}

/// GNOME ignores GPUI's ICCCM `WM_CHANGE_STATE` iconify. EWMH HIDDEN on the
/// root (not ConfigureWindow / `_NET_ACTIVE_WINDOW` on GPUI's XID).
pub fn iconify_main_window() {
    if let Err(err) = set_hidden(true) {
        eprintln!("{APP_SLUG}: iconify: {err}");
    }
}

pub fn deiconify_main_window() {
    if let Err(err) = set_hidden(false) {
        eprintln!("{APP_SLUG}: deiconify: {err}");
    }
}

static OS_CURSOR_HIDDEN: AtomicBool = AtomicBool::new(false);

thread_local! {
    static OS_CURSOR: RefCell<Option<OsCursor>> = const { RefCell::new(None) };
}

/// Replace the GPUI Arrow with an ARGB hollow-circle cursor. Mutter rejects
/// empty 1-bit cursors and ignores XFixes HideCursor. Keep the connection
/// so the cursor id stays alive. Do not ConfigureWindow.
pub fn set_os_cursor_visible(visible: bool) {
    let hide = !visible;
    let already = OS_CURSOR_HIDDEN.swap(hide, Ordering::SeqCst) == hide;
    if already {
        if hide {
            reassert_hidden_os_cursor();
        }
        return;
    }
    if let Err(err) = apply_os_cursor(hide) {
        OS_CURSOR_HIDDEN.store(!hide, Ordering::SeqCst);
        eprintln!("{APP_SLUG}: os cursor: {err}");
    }
}

pub fn reassert_hidden_os_cursor() {
    if !OS_CURSOR_HIDDEN.load(Ordering::SeqCst) {
        return;
    }
    if let Err(err) = apply_os_cursor(true) {
        eprintln!("{APP_SLUG}: os cursor: {err}");
    }
}

struct OsCursor {
    conn: x11rb::rust_connection::RustConnection,
    eraser: u32,
    arrow: u32,
}

impl OsCursor {
    fn open() -> anyhow::Result<Self> {
        use x11rb::connection::Connection;
        let (conn, _) = x11rb::connect(None)?;
        let arrow = load_left_ptr(&conn)?;
        let root = conn.setup().roots[0].root;
        let win = our_window(&conn, root)?.unwrap_or(root);
        let eraser = create_eraser_cursor(&conn, win)?;
        Ok(Self {
            conn,
            eraser,
            arrow,
        })
    }
}

fn apply_os_cursor(hide: bool) -> anyhow::Result<()> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ChangeWindowAttributesAux, ConnectionExt};

    OS_CURSOR.with(|slot| {
        if slot.borrow().is_none() {
            *slot.borrow_mut() = Some(OsCursor::open()?);
        }
        let guard = slot.borrow();
        let cur = guard.as_ref().expect("os cursor");
        let root = cur.conn.setup().roots[0].root;
        let Some(win) = our_window(&cur.conn, root)? else {
            anyhow::bail!("no gpui window");
        };
        let cursor = if hide { cur.eraser } else { cur.arrow };
        cur.conn
            .change_window_attributes(win, &ChangeWindowAttributesAux::new().cursor(cursor))?;
        cur.conn.flush()?;
        Ok(())
    })
}

fn create_eraser_cursor(
    conn: &impl x11rb::connection::Connection,
    drawable: u32,
) -> anyhow::Result<u32> {
    use x11rb::protocol::render::{ConnectionExt as RenderExt, CreatePictureAux, PictType};
    use x11rb::protocol::xproto::{ConnectionExt, ImageFormat};

    const SIZE: u16 = 32;
    let formats = conn.render_query_pict_formats()?.reply()?;
    let argb = formats
        .formats
        .iter()
        .find(|f| f.type_ == PictType::DIRECT && f.depth == 32 && f.direct.alpha_mask != 0)
        .ok_or_else(|| anyhow::anyhow!("no ARGB pictformat"))?;
    let pixmap = conn.generate_id()?;
    conn.create_pixmap(32, pixmap, drawable, SIZE, SIZE)?;
    let gc = conn.generate_id()?;
    conn.create_gc(gc, pixmap, &Default::default())?;
    conn.put_image(
        ImageFormat::Z_PIXMAP,
        pixmap,
        gc,
        SIZE,
        SIZE,
        0,
        0,
        0,
        32,
        &eraser_cursor_bgra(SIZE),
    )?;
    conn.free_gc(gc)?;
    let picture = conn.generate_id()?;
    conn.render_create_picture(picture, pixmap, argb.id, &CreatePictureAux::new())?;
    let cursor = conn.generate_id()?;
    conn.render_create_cursor(cursor, picture, SIZE / 2, SIZE / 2)?;
    conn.render_free_picture(picture)?;
    conn.free_pixmap(pixmap)?;
    Ok(cursor)
}

fn eraser_cursor_bgra(size: u16) -> Vec<u8> {
    let size = usize::from(size);
    let mid = (size as f32 - 1.0) * 0.5;
    let r = 8.0;
    let mut px = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let d = ((x as f32 - mid).hypot(y as f32 - mid) - r).abs();
            let a = if d <= 1.1 {
                255
            } else if d <= 2.1 {
                70
            } else {
                0
            };
            if a == 0 {
                continue;
            }
            let i = (y * size + x) * 4;
            if d <= 1.1 {
                px[i] = 20;
                px[i + 1] = 20;
                px[i + 2] = 20;
            } else {
                px[i] = 255;
                px[i + 1] = 255;
                px[i + 2] = 255;
            }
            px[i + 3] = a;
        }
    }
    px
}

fn load_left_ptr(conn: &impl x11rb::connection::Connection) -> anyhow::Result<u32> {
    use x11rb::protocol::xproto::ConnectionExt;
    const XC_LEFT_PTR: u16 = 68;
    let font = conn.generate_id()?;
    conn.open_font(font, b"cursor")?;
    let cursor = conn.generate_id()?;
    let result = conn.create_glyph_cursor(
        cursor,
        font,
        font,
        XC_LEFT_PTR,
        XC_LEFT_PTR + 1,
        0,
        0,
        0,
        0xffff,
        0xffff,
        0xffff,
    );
    let _ = conn.close_font(font);
    result?;
    Ok(cursor)
}

/// Block until the main window is no longer viewable, then a short compositor
/// settle so xcap does not catch the minimize animation.
pub fn wait_until_iconified() -> anyhow::Result<()> {
    use std::time::{Duration, Instant};
    use x11rb::connection::Connection;
    let (conn, screen_num) =
        x11rb::connect(None).map_err(|err| anyhow::anyhow!("x11 connect for hide wait: {err}"))?;
    let root = conn.setup().roots[screen_num].root;
    let deadline = Instant::now() + Duration::from_millis(700);
    loop {
        if main_window_hidden_on(&conn, root) {
            std::thread::sleep(Duration::from_millis(120));
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(16));
    }
}

fn intern(conn: &impl x11rb::connection::Connection, name: &str) -> anyhow::Result<u32> {
    use x11rb::protocol::xproto::ConnectionExt;
    Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
}

pub(crate) fn overlay_scrolling() -> anyhow::Result<Option<bool>> {
    use x11rb::protocol::xproto::ConnectionExt;
    let (conn, screen) = x11rb::connect(None)?;
    let selection = intern(&conn, &format!("_XSETTINGS_S{screen}"))?;
    let owner = conn.get_selection_owner(selection)?.reply()?.owner;
    if owner == x11rb::NONE {
        return Ok(None);
    }
    let atom = intern(&conn, "_XSETTINGS_SETTINGS")?;
    let reply = conn
        .get_property(false, owner, atom, atom, 0, 65536)?
        .reply()?;
    Ok(parse_overlay_scrolling(&reply.value))
}

// XSETTINGS strings are padded to four bytes. The manager supplies its byte order.
fn parse_overlay_scrolling(data: &[u8]) -> Option<bool> {
    let u32_at: fn([u8; 4]) -> u32 = match *data.first()? {
        0 => u32::from_le_bytes,
        1 => u32::from_be_bytes,
        _ => return None,
    };
    let mut rest = data.get(12..)?;
    for _ in 0..u32_at(data[8..12].try_into().ok()?) {
        let kind = *rest.first()?;
        let len = *rest.get(2..)?.first_chunk()?;
        let len = if data[0] == 0 {
            u16::from_le_bytes(len)
        } else {
            u16::from_be_bytes(len)
        } as usize;
        let name = rest.get(4..4 + len)?;
        rest = rest.get(8 + len.next_multiple_of(4)..)?;
        let value = u32_at(*rest.first_chunk()?);
        if kind == 0 && name == b"Gtk/OverlayScrolling" {
            return Some(value != 0);
        }
        let size = match kind {
            0 => 4,
            1 => 4 + value.checked_next_multiple_of(4)? as usize,
            2 => 8,
            _ => return None,
        };
        rest = rest.get(size..)?;
    }
    None
}

fn our_window(conn: &impl x11rb::connection::Connection, root: u32) -> anyhow::Result<Option<u32>> {
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
    let net_client_list = intern(conn, "_NET_CLIENT_LIST")?;
    let net_wm_pid = intern(conn, "_NET_WM_PID")?;
    let pid = std::process::id();
    let reply = conn
        .get_property(false, root, net_client_list, AtomEnum::WINDOW, 0, 8192)?
        .reply()?;
    let Some(values) = reply.value32() else {
        return Ok(None);
    };
    for win in values {
        let match_pid = conn
            .get_property(false, win, net_wm_pid, AtomEnum::CARDINAL, 0, 1)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32()?.next())
            == Some(pid);
        if match_pid {
            return Ok(Some(win));
        }
    }
    Ok(None)
}

fn set_hidden(hide: bool) -> anyhow::Result<()> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt, EventMask};

    let (conn, screen_num) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen_num].root;
    let Some(win) = our_window(&conn, root)? else {
        return Ok(());
    };

    let net_wm_state = intern(&conn, "_NET_WM_STATE")?;
    let hidden = intern(&conn, "_NET_WM_STATE_HIDDEN")?;
    let wm_change_state = intern(&conn, "WM_CHANGE_STATE")?;
    let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
    let action = if hide { 1 } else { 0 };
    // source 1 = application. Do not use pager (2).
    let ev = ClientMessageEvent::new(32, win, net_wm_state, [action, hidden, 0, 1, 0]);
    conn.send_event(false, root, mask, ev)?;

    // ICCCM fallback (what GPUI minimize sends). 3 = Iconic, 1 = Normal.
    let iconic = if hide { 3 } else { 1 };
    let ev = ClientMessageEvent::new(32, win, wm_change_state, [iconic, 0, 0, 0, 0]);
    conn.send_event(false, root, mask, ev)?;
    conn.flush()?;
    Ok(())
}

fn main_window_hidden_on(conn: &impl x11rb::connection::Connection, root: u32) -> bool {
    (|| -> anyhow::Result<bool> {
        use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, MapState};
        let Some(win) = our_window(conn, root)? else {
            return Ok(false);
        };
        let attrs = conn.get_window_attributes(win)?.reply()?;
        if attrs.map_state != MapState::VIEWABLE {
            return Ok(true);
        }
        let hidden = intern(conn, "_NET_WM_STATE_HIDDEN")?;
        let state = intern(conn, "_NET_WM_STATE")?;
        let reply = conn
            .get_property(false, win, state, AtomEnum::ATOM, 0, 64)?
            .reply()?;
        Ok(reply
            .value32()
            .is_some_and(|mut vals| vals.any(|atom| atom == hidden)))
    })()
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    #[test]
    fn overlay_scrolling_follows_xsettings_and_skips_other_types() {
        use super::parse_overlay_scrolling;
        let mut data = b"\0\0\0\0\0\0\0\0\x03\0\0\0".to_vec();
        data.extend_from_slice(b"\x01\0\x03\0Key\0\0\0\0\0\x01\0\0\0x\0\0\0");
        data.extend_from_slice(b"\x02\0\x04\0Tint\0\0\0\0");
        data.extend_from_slice(&[0; 8]);
        data.extend_from_slice(b"\0\0\x14\0Gtk/OverlayScrolling\0\0\0\0");
        assert_eq!(parse_overlay_scrolling(&data), None);
        data.extend_from_slice(&1_u32.to_le_bytes());
        assert_eq!(parse_overlay_scrolling(&data), Some(true));
        let always = b"\x01\0\0\0\0\0\0\0\0\0\0\x01\0\0\0\x14Gtk/OverlayScrolling\0\0\0\0\0\0\0\0";
        assert_eq!(parse_overlay_scrolling(always), Some(false));
    }

    #[test]
    fn iconify_does_not_poke_gpui_xid() {
        let src = include_str!("linux.rs");
        let hide = src
            .split("fn set_hidden")
            .nth(1)
            .expect("set_hidden")
            .split("fn main_window_hidden")
            .next()
            .expect("body");
        assert!(
            !hide.contains("NET_ACTIVE_WINDOW"),
            "iconify must not send _NET_ACTIVE_WINDOW"
        );
        assert!(
            !hide.contains("configure_window"),
            "iconify must not ConfigureWindow GPUI's XID"
        );
        assert!(hide.contains("NET_WM_STATE_HIDDEN"));
    }

    #[test]
    fn hide_os_cursor_does_not_poke_gpui_xid() {
        let src = include_str!("linux.rs");
        let body = src
            .split("fn apply_os_cursor")
            .nth(1)
            .expect("apply_os_cursor")
            .split("fn create_eraser_cursor")
            .next()
            .expect("body");
        assert!(
            !body.contains("NET_ACTIVE_WINDOW"),
            "eraser cursor hide must not send _NET_ACTIVE_WINDOW"
        );
        assert!(
            !body.contains("configure_window"),
            "eraser cursor hide must not ConfigureWindow GPUI's XID"
        );
        assert!(src.contains("create_eraser_cursor"));
        assert!(body.contains("change_window_attributes"));
    }

    #[test]
    fn eraser_cursor_is_a_hollow_ring() {
        let px = super::eraser_cursor_bgra(32);
        let at = |x: usize, y: usize| {
            let i = (y * 32 + x) * 4;
            (px[i + 3], px[i])
        };
        assert_eq!(at(16, 16).0, 0, "center is transparent");
        assert!(at(16, 16 - 8).0 > 200, "ring is opaque");
        assert_eq!(at(0, 0).0, 0, "corner is transparent");
    }

    #[test]
    fn wait_until_iconified_connect_failure_is_an_error() {
        let src = include_str!("linux.rs");
        let body = src
            .split("pub fn wait_until_iconified")
            .nth(1)
            .expect("wait_until_iconified")
            .split("fn intern")
            .next()
            .expect("body");
        assert!(
            body.contains("-> anyhow::Result"),
            "hide wait must report X connect failure"
        );
        assert!(
            !body.contains("let Ok((conn, screen_num))"),
            "must not ignore x11rb::connect errors"
        );
    }
}
