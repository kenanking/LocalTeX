use std::sync::mpsc::Sender;
use std::thread;

use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::desktop::DesktopCmd;
use crate::i18n::t;
use crate::icon;
use crate::identity::{APP_NAME, APP_SLUG};

pub struct Tray {
    _icon: TrayIcon,
    menu: Menu,
    update: Option<MenuItem>,
    capture: MenuItem,
    show: MenuItem,
    quit: MenuItem,
}

impl Tray {
    pub fn refresh(&mut self, update: Option<String>) {
        self.capture.set_text(t("tray.capture"));
        self.show.set_text(t("tray.show"));
        self.quit.set_text(t("tray.quit"));
        match (&self.update, update) {
            (None, Some(label)) => {
                let item = MenuItem::with_id("install-update", label, true, None);
                if let Err(err) = self.menu.insert(&item, 2) {
                    eprintln!("{APP_SLUG}: tray update item: {err}");
                } else {
                    self.update = Some(item);
                }
            }
            (Some(item), Some(label)) => item.set_text(label),
            (Some(item), None) => {
                if let Err(err) = self.menu.remove(item) {
                    eprintln!("{APP_SLUG}: remove tray update item: {err}");
                } else {
                    self.update = None;
                }
            }
            (None, None) => {}
        }
    }
}

pub fn start_tray(tx: Sender<DesktopCmd>) -> Option<Tray> {
    let icon = match app_icon() {
        Ok(icon) => icon,
        Err(err) => {
            eprintln!("{APP_SLUG}: tray icon pixels: {err}");
            return None;
        }
    };

    let capture = MenuItem::with_id("capture", t("tray.capture"), true, None);
    let show = MenuItem::with_id("show", t("tray.show"), true, None);
    let quit = MenuItem::with_id("quit", t("tray.quit"), true, None);
    let menu = Menu::new();
    for result in [
        menu.append(&capture),
        menu.append(&show),
        menu.append(&PredefinedMenuItem::separator()),
        menu.append(&quit),
    ] {
        if let Err(err) = result {
            eprintln!("{APP_SLUG}: tray menu: {err}");
            return None;
        }
    }

    let tray = match TrayIconBuilder::new()
        .with_menu(Box::new(menu.clone()))
        .with_tooltip(APP_NAME)
        .with_icon(icon)
        .build()
    {
        Ok(tray) => tray,
        Err(err) => {
            eprintln!("{APP_SLUG}: tray icon failed: {err}");
            return None;
        }
    };

    let menu_tx = tx.clone();
    thread::spawn(move || {
        let receiver = MenuEvent::receiver();
        while let Ok(event) = receiver.recv() {
            let cmd = if event.id == MenuId::new("capture") {
                DesktopCmd::Capture
            } else if event.id == MenuId::new("show") {
                DesktopCmd::Show
            } else if event.id == MenuId::new("install-update") {
                DesktopCmd::InstallUpdate
            } else if event.id == MenuId::new("quit") {
                DesktopCmd::Quit
            } else {
                continue;
            };
            if let Err(err) = menu_tx.send(cmd) {
                eprintln!("{APP_SLUG}: tray send: {err}");
                break;
            }
        }
    });

    thread::spawn(move || {
        let receiver = TrayIconEvent::receiver();
        while let Ok(event) = receiver.recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
                && let Err(err) = tx.send(DesktopCmd::Show)
            {
                eprintln!("{APP_SLUG}: tray send: {err}");
                break;
            }
        }
    });

    Some(Tray {
        _icon: tray,
        menu,
        update: None,
        capture,
        show,
        quit,
    })
}

fn app_icon() -> Result<Icon, String> {
    let (w, h, rgba) = icon::rgba_bytes(32);
    Icon::from_rgba(rgba, w, h).map_err(|err| err.to_string())
}
