//! `kept tray`: the Kept mark in the menu bar (macOS) or the system tray (Linux,
//! Windows). At rest it is still and takes the colour of the bar; while Kept searches or
//! embeds, a wave leaves the dot and widens, in the accent that reads on a dark bar or on
//! a light one. `kept tray install` starts it at login.
//!
//! Nothing here is on a timer. The warm process says when it starts and stops working,
//! with a datagram on `tray.sock`, and the menu reads its figures when the pointer
//! arrives. The database stays open between two looks, and the notes are counted again
//! only when something was written.
//!
//! macOS and Windows go through tray-icon and a tao event loop. Linux speaks the
//! StatusNotifierItem protocol over D-Bus (ksni, pure Rust): KDE, and GNOME with the
//! AppIndicator extension, show it without GTK on either side.

use crate::{conflict_of, now_secs, root, socket_path, state_file, ui};
use kept::store::{event, models::Known, Store};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::time::Duration;
#[cfg(not(target_os = "linux"))]
use std::time::Instant;
#[cfg(not(target_os = "linux"))]
use tao::event::{Event, StartCause};
#[cfg(not(target_os = "linux"))]
use tao::event_loop::{ControlFlow, EventLoopBuilder};
#[cfg(not(target_os = "linux"))]
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
#[cfg(not(target_os = "linux"))]
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

const LABEL: &str = "io.github.codexofc.kept";

/// The mark, for a bar 22 points high: the dot of the logo and its arcs, fewer and
/// thicker. Radius, start and end in degrees, in a frame that goes from -1 to 1.
const ARCS: [(f32, f32, f32); 3] = [(0.42, -205.0, 25.0), (0.80, -160.0, -20.0), (0.80, 40.0, 140.0)];
const STROKE: f32 = 0.15;
const DOT: f32 = 0.17;
#[cfg(any(test, not(target_os = "linux")))]
const SIZE: u32 = 44;
/// The wave: a second long, at twelve frames a second.
const FRAMES: usize = 12;
const FRAME: Duration = Duration::from_millis(1000 / FRAMES as u64);
/// The accent on a dark bar, and on a light one.
const ON_DARK: [u8; 3] = [255, 138, 76];
#[cfg(not(target_os = "linux"))]
const ON_LIGHT: [u8; 3] = [183, 65, 14];

/// How lit the ring `ring` is (the dot, the inner arc, the outer ones) in a frame.
fn wave(frame: usize, ring: usize) -> f32 {
    let phase = std::f32::consts::TAU * (frame as f32 / FRAMES as f32 - ring as f32 / 3.4);
    let lit = 0.28 + 0.72 * (0.5 + 0.5 * phase.cos()).powf(1.6);
    // The dot is the note itself: it dims and never goes out.
    if ring == 0 {
        lit.max(0.65)
    } else {
        lit
    }
}

/// The mark as a square RGBA bitmap, antialiased. Without a frame, every ring is lit.
fn mark(size: u32, [r, g, b]: [u8; 3], frame: Option<usize>) -> Vec<u8> {
    const SUB: u32 = 4;
    let lit = [0, 1, 2].map(|ring| frame.map_or(1.0, |f| wave(f, ring)));
    let at = |x: f32, y: f32| -> f32 {
        let (radius, angle) = (x.hypot(y), y.atan2(x).to_degrees());
        if radius <= DOT {
            return lit[0];
        }
        let hit = ARCS.iter().find(|(arc, from, to)| {
            let away = ((angle - (from + to) / 2.0 + 180.0).rem_euclid(360.0) - 180.0).abs();
            let cap = |end: f32| (x - arc * end.to_radians().cos()).hypot(y - arc * end.to_radians().sin()) <= STROKE / 2.0;
            ((radius - arc).abs() <= STROKE / 2.0 && away <= (to - from) / 2.0) || cap(*from) || cap(*to)
        });
        hit.map_or(0.0, |(arc, ..)| lit[if *arc < 0.6 { 1 } else { 2 }])
    };
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let point = |p: u32, i: u32| (p as f32 + (i as f32 + 0.5) / SUB as f32) / size as f32 * 2.0 - 1.0;
            let sum: f32 = (0..SUB * SUB).map(|i| at(point(px, i % SUB), point(py, i / SUB))).sum();
            out.extend([r, g, b, (sum / (SUB * SUB) as f32 * 255.0).round() as u8]);
        }
    }
    out
}

/// What the menu knows of the memory, kept from one look to the next.
struct Memory {
    root: PathBuf,
    /// Where the copies of the notes are written to be read.
    copies: PathBuf,
    held: Option<(Stamp, Result<Opened, String>)>,
}

/// Which file was opened: inode, time of the last change, length.
type Stamp = (u64, i64, i64, u64);

struct Opened {
    store: Store,
    /// The count, how much of them is read, and the `data_version` it was made at.
    counted: Option<(i64, usize, f32)>,
}

impl Memory {
    fn new(root: PathBuf) -> Memory {
        Memory { copies: kept::paths::reading_copies(&root), root, held: None }
    }

    /// The database, `None` when there is none. It is opened again only when another file
    /// took its place, or when one that could not be opened has changed.
    fn opened(&mut self) -> Result<Option<&mut Opened>, String> {
        let path = Store::path(&self.root);
        let stamp = match std::fs::metadata(&path) {
            Ok(m) => (m.ino(), m.mtime(), m.mtime_nsec(), m.len()),
            Err(e) => {
                self.held = None;
                return if e.kind() == std::io::ErrorKind::NotFound { Ok(None) } else { Err(format!("{}: {e}", path.display())) };
            }
        };
        // Writes move the time and the length of an open database: its inode alone counts.
        let same = self.held.as_ref().is_some_and(|(was, opened)| if opened.is_ok() { was.0 == stamp.0 } else { *was == stamp });
        if !same {
            self.held = None;
        }
        let (_, opened) = self.held.get_or_insert_with(|| {
            let store = Store::existing(&self.root).and_then(|s| s.ok_or_else(|| format!("{} is gone", path.display())));
            (stamp, store.map(|store| Opened { store, counted: None }))
        });
        // The menu is narrow: the file is named without its folder.
        opened.as_mut().map(Some).map_err(|e| e.replace(&format!("{}/", self.root.display()), ""))
    }

    fn count(&mut self) -> Result<Option<(usize, f32)>, String> {
        let Some(Opened { store, counted }) = self.opened()? else { return Ok(None) };
        let version = store.data_version()?;
        let (n, read) = match *counted {
            Some((at, n, read)) if at == version => (n, read),
            _ => {
                // Of the new model if there is one on its way, else of the one that answers.
                let (models, wanted) = (store.models()?, kept::paths::model_dir());
                let coming = |m: &&Known| !m.answers && m.vectors > 0 && wanted.file_name().is_some_and(|name| *name == *m.name);
                let reading = models.iter().find(coming).or_else(|| models.iter().find(|m| m.answers));
                (store.count()?, reading.map_or(Ok(1.0), |m| store.share_read(m))?)
            }
        };
        *counted = Some((version, n, read));
        Ok(Some((n, read)))
    }

    /// The first line of the menu: the notes, or why there is no figure to give.
    fn notes_label(&mut self) -> String {
        match self.count() {
            Ok(Some((n, read))) => {
                let notes = format!("{n} note{}", if n == 1 { "" } else { "s" });
                // The menu says it as long as it lasts: a first reading takes minutes.
                if read < 1.0 {
                    format!("{notes}, {:.0} % read, answers already", (100.0 * read).floor())
                } else {
                    notes
                }
            }
            Ok(None) => "No database yet: run `kept import`".into(),
            Err(e) => e,
        }
    }

    /// The last notes read, most recent first, as name and key.
    fn recent(&mut self, count: usize) -> Vec<(String, String)> {
        let Ok(Some(Opened { store, .. })) = self.opened() else { return Vec::new() };
        let read = store.last_read(count).unwrap_or_default();
        read.into_iter().map(|key| (event::name_of(&key).to_string(), key)).collect()
    }

    /// Writes a note to a file of its own, to be read: changing it changes nothing.
    fn copy(&mut self, key: &str) -> Result<PathBuf, String> {
        let store = &self.opened()?.ok_or("this memory has no database: run `kept import`")?.store;
        let entry = store.get(key)?.ok_or_else(|| format!("not found: {key}"))?;
        let name: String = event::name_of(key).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let plain = |c: char| c.is_alphanumeric() || "-_.".contains(c);
        let quoted = if name.chars().all(plain) && !name.starts_with('-') { name.clone() } else { format!("'{}'", name.replace('\'', "'\\''")) };
        // Two projects may share a name: `edit` then asks which one.
        let project = match (store.find(event::name_of(key), None), key.rsplit_once('/')) {
            (Err(_), Some((project, _))) => format!(" --project {project}"),
            _ => String::new(),
        };
        let file = kept::paths::reading_copy(&self.root, key);
        let text = format!("A copy to read: `kept edit {quoted}{project}` changes the note.\n\n{}{}", conflict_of(&entry), entry.note.render());
        own_folder(&self.copies)?;
        let failed = |e: std::io::Error| format!("{}: {e}", file.display());
        let _ = std::fs::remove_file(&file);
        // A new file, so never through a link left in its place.
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&file).and_then(|mut f| f.write_all(text.as_bytes())).map_err(failed)?;
        Ok(file)
    }

    fn show(&mut self, key: &str) {
        match self.copy(key) {
            Ok(file) => open(&file),
            Err(e) => eprintln!("kept: {e}"),
        }
    }

    // shortcut: a signal (logout, ctrl-C) leaves the copies until the next start or the
    // cleaning of the temporary folder. Catch SIGTERM if that is too long.
    fn forget_copies(&self) {
        let _ = std::fs::remove_dir_all(&self.copies);
    }
}

/// A folder for this user alone: the temporary folder of Linux is shared, and another could
/// have made it first.
fn own_folder(dir: &Path) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("{}: {e}", dir.display());
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        made => return made.map_err(failed),
    }
    let found = std::fs::symlink_metadata(dir).map_err(failed)?;
    if !found.is_dir() || found.uid() != unsafe { libc::getuid() } {
        return Err(format!("{} is not a folder of yours", dir.display()));
    }
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(failed)
}

/// The figures of the menu, read when it is about to open.
struct Figures {
    notes: String,
    last: String,
}

fn figures(memory: &mut Memory) -> Figures {
    let last = std::fs::read(state_file("usage.log")).ok().and_then(|log| {
        String::from_utf8_lossy(&log).lines().rev().find_map(|l| {
            let mut f = l.split('\t');
            let (at, command, took) = (f.next()?.parse::<u64>().ok()?, f.next()?, f.next()?.strip_suffix("ms")?.parse::<u64>().ok()?);
            matches!(command, "search" | "answer" | "hook").then_some((at, took)).filter(|&(_, took)| took > 0)
        })
    });
    Figures {
        notes: memory.notes_label(),
        last: last.map_or("No search yet".into(), |(at, took)| format!("Last search {}, in {:.1} s", ago(now_secs().saturating_sub(at)), took as f32 / 1000.0)),
    }
}

fn ago(seconds: u64) -> String {
    match seconds {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", seconds / 60),
        3600..=86_399 => format!("{} h ago", seconds / 3600),
        _ => format!("{} d ago", seconds / 86_400),
    }
}

/// The socket where the warm process says what it does, held by one tray per root.
fn listen() -> Result<(UnixDatagram, std::fs::File), String> {
    let lock = std::fs::File::create(state_file("tray.lock")).map_err(|e| e.to_string())?;
    if unsafe { libc::flock(std::os::fd::AsRawFd::as_raw_fd(&lock), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        // Not a failure: launchd starts again what fails.
        println!("the mark is already there");
        std::process::exit(0);
    }
    let path = state_file("tray.sock");
    let _ = std::fs::remove_file(&path);
    let socket = UnixDatagram::bind(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((socket, lock))
}

/// Waits for the next word of the warm process: whether it is working.
fn next_word(socket: &UnixDatagram) -> bool {
    let mut word = [0u8; 8];
    loop {
        if let Ok(n) = socket.recv(&mut word) {
            return &word[..n] == b"busy";
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// A warm process killed at work never says it stopped.
fn still_working() -> bool {
    std::os::unix::net::UnixStream::connect(socket_path()).is_ok()
}

fn detached(args: &[&str]) {
    if let Some(exe) = crate::exe() {
        let child = std::process::Command::new(exe)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        // Collected when it ends, this process lives for days.
        std::thread::spawn(move || child.map(|mut c| c.wait()));
    }
}

fn open(path: &std::path::Path) {
    let opener = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let _ = std::process::Command::new(opener).arg(path).spawn();
}

#[cfg(target_os = "linux")]
pub fn run() -> Result<(), String> {
    use ksni::blocking::TrayMethods;
    use ksni::menu::{CheckmarkItem, MenuItem, StandardItem, SubMenu};

    struct Item {
        frame: Option<usize>,
        memory: std::sync::Mutex<Memory>,
        quit: std::sync::mpsc::Sender<()>,
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            "kept".into()
        }
        fn title(&self) -> String {
            "Kept".into()
        }
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            // The panels of Linux do not say their colour: white at rest, the accent of
            // dark bars at work. ARGB in network byte order.
            let rgba = mark(64, if self.frame.is_some() { ON_DARK } else { [235, 235, 235] }, self.frame);
            let data = rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
            vec![ksni::Icon { width: 64, height: 64, data }]
        }
        fn menu(&self) -> Vec<MenuItem<Self>> {
            let mut memory = self.memory.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let figures = figures(&mut memory);
            // A lone underscore marks a shortcut key in these menus, and is not shown.
            let shown = |label: String| label.replace('_', "__");
            let notes = memory
                .recent(5)
                .into_iter()
                .map(|(name, key)| {
                    let activate = Box::new(move |item: &mut Self| item.memory.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner).show(&key));
                    StandardItem { label: shown(name), activate, ..Default::default() }.into()
                })
                .collect();
            vec![
                StandardItem { label: shown(figures.notes), enabled: false, ..Default::default() }.into(),
                SubMenu { label: "Recent notes".into(), submenu: notes, ..Default::default() }.into(),
                StandardItem { label: "Update the index".into(), activate: Box::new(|_| detached(&["index"])), ..Default::default() }.into(),
                MenuItem::Separator,
                StandardItem { label: figures.last, enabled: false, ..Default::default() }.into(),
                SubMenu {
                    label: "Settings".into(),
                    submenu: vec![
                        CheckmarkItem { label: "Open at login".into(), checked: at_login(), activate: Box::new(|_| toggle_login()), ..Default::default() }
                            .into(),
                        StandardItem { label: "Free the memory now".into(), activate: Box::new(|_| detached(&["stop"])), ..Default::default() }.into(),
                        MenuItem::Separator,
                        StandardItem {
                            label: QUIT.into(),
                            activate: Box::new(|item: &mut Self| {
                                let _ = item.quit.send(());
                            }),
                            ..Default::default()
                        }
                        .into(),
                    ],
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    let (socket, _lock) = listen()?;
    let memory = Memory::new(root());
    memory.forget_copies();
    let copies = memory.copies.clone();
    let (quit, asked) = std::sync::mpsc::channel();
    let handle = Item { frame: None, memory: std::sync::Mutex::new(memory), quit }
        .spawn()
        .map_err(|e| format!("no status notifier host on this desktop (KDE, or GNOME with the AppIndicator extension): {e}"))?;
    std::thread::spawn(move || {
        let mut busy = false;
        loop {
            busy = if busy {
                // One whole wave, then a look at what was said meanwhile.
                for frame in 0..FRAMES {
                    if handle.update(|item| item.frame = Some(frame)).is_none() {
                        return;
                    }
                    std::thread::sleep(FRAME);
                }
                let _ = socket.set_nonblocking(true);
                let mut word = [0u8; 8];
                let mut said = None;
                while let Ok(n) = socket.recv(&mut word) {
                    said = Some(&word[..n] == b"busy");
                }
                let _ = socket.set_nonblocking(false);
                said.unwrap_or_else(still_working)
            } else {
                handle.update(|item| item.frame = None);
                next_word(&socket)
            };
        }
    });
    let _ = asked.recv();
    let _ = std::fs::remove_dir_all(copies);
    Ok(())
}

/// Keeps the place of the mark between two starts. Without a name, macOS puts it first on
/// the left each time, against the notch, and hides it there as soon as the bar is full:
/// it looked gone after a restart. The first place is near the clock, and the one it is
/// dragged to with the command key stays.
#[cfg(target_os = "macos")]
fn keep_place(tray: Option<&TrayIcon>) {
    use objc2_foundation::{NSString, NSUserDefaults};
    match tray.and_then(TrayIcon::ns_status_item) {
        Some(item) => item.setAutosaveName(Some(&NSString::from_str(LABEL))),
        None => {
            let (key, saved) = (NSString::from_str(&format!("NSStatusItem Preferred Position {LABEL}")), NSUserDefaults::standardUserDefaults());
            if saved.objectForKey(&key).is_none() {
                saved.setDouble_forKey(FROM_THE_RIGHT, &key);
            }
        }
    }
}

/// Points between the mark and the right edge of the screen, the first time.
#[cfg(target_os = "macos")]
const FROM_THE_RIGHT: f64 = 260.0;

/// What reaches the event loop.
#[cfg(not(target_os = "linux"))]
enum Signal {
    Working(bool),
    Pointer,
    Chosen(MenuId),
}

/// Whether the bar under the mark is dark, which the wallpaper decides as much as the
/// theme, and whether the person asked for less motion.
#[cfg(target_os = "macos")]
fn bar(tray: &TrayIcon) -> (bool, bool) {
    let still = objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    let Some(main) = objc2::MainThreadMarker::new() else { return (true, still) };
    let dark = tray.ns_status_item().and_then(|i| i.button(main)).is_none_or(|b| {
        use objc2_app_kit::NSAppearanceCustomization;
        b.effectiveAppearance().name().to_string().contains("Dark")
    });
    (dark, still)
}

#[cfg(all(not(target_os = "linux"), not(target_os = "macos")))]
fn bar(_: &TrayIcon) -> (bool, bool) {
    (true, false)
}

#[cfg(not(target_os = "linux"))]
pub fn run() -> Result<(), String> {
    let (socket, lock) = listen()?;
    let mut event_loop = EventLoopBuilder::<Signal>::with_user_event().build();
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
    }
    let words = event_loop.create_proxy();
    std::thread::spawn(move || while words.send_event(Signal::Working(next_word(&socket))).is_ok() {});
    let chosen = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| drop(chosen.send_event(Signal::Chosen(e.id)))));
    let pointer = event_loop.create_proxy();
    TrayIconEvent::set_event_handler(Some(move |e| {
        if matches!(e, TrayIconEvent::Enter { .. }) {
            let _ = pointer.send_event(Signal::Pointer);
        }
    }));

    let error = |e: tray_icon::menu::Error| e.to_string();
    let notes = MenuItem::new("No database yet", false, None);
    let read = Submenu::new("Recent notes", true);
    let index = MenuItem::new("Update the index", true, None);
    let last = MenuItem::new("No search yet", false, None);
    let login = CheckMenuItem::new("Open at login", true, at_login(), None);
    let free = MenuItem::new("Free the memory now", true, None);
    let quit = MenuItem::new(QUIT, true, None);
    // Leaving is one level down: at the end of the list, it was one slip away.
    let settings = Submenu::with_items("Settings", true, &[&login, &free, &PredefinedMenuItem::separator(), &quit]).map_err(error)?;
    let menu = Menu::new();
    menu.append_items(&[&notes, &read, &index, &PredefinedMenuItem::separator(), &last, &settings]).map_err(error)?;

    let icon = |rgba: Vec<u8>| Icon::from_rgba(rgba, SIZE, SIZE).map_err(|e| e.to_string());
    // A template on macOS: the bar paints it, black or white, and follows the wallpaper.
    let rest = icon(mark(SIZE, if cfg!(target_os = "macos") { [0, 0, 0] } else { [235, 235, 235] }, None))?;
    let frames = |accent: [u8; 3]| (0..FRAMES).map(|f| icon(mark(SIZE, accent, Some(f)))).collect::<Result<Vec<Icon>, String>>();
    let waves = [frames(ON_LIGHT)?, frames(ON_DARK)?];
    let steady = [icon(mark(SIZE, ON_LIGHT, None))?, icon(mark(SIZE, ON_DARK, None))?];

    let mut tray: Option<TrayIcon> = None;
    let mut shown: Vec<(MenuId, String)> = Vec::new();
    let mut memory = Memory::new(root());
    memory.forget_copies();
    let mut working = false;
    let mut frame: Option<usize> = None;
    let mut due = Instant::now();
    let mut failure = None;
    let mut looked = false;
    event_loop.run(move |event, _, control_flow| {
        let _held = &lock;
        match event {
            Event::NewEvents(StartCause::Init) => {
                #[cfg(target_os = "macos")]
                keep_place(None);
                // macOS wants the item created once the loop runs, not before.
                match TrayIconBuilder::new().with_menu(Box::new(menu.clone())).with_icon(rest.clone()).with_icon_as_template(true).with_tooltip("Kept").build()
                {
                    Ok(t) => {
                        #[cfg(target_os = "macos")]
                        keep_place(Some(&t));
                        tray = Some(t);
                    }
                    Err(e) => failure = Some(e.to_string()),
                }
            }
            Event::UserEvent(Signal::Working(now)) => {
                working = now;
                if now && frame.is_none() {
                    (frame, due) = (Some(0), Instant::now());
                }
            }
            Event::UserEvent(Signal::Pointer) => looked = true,
            Event::UserEvent(Signal::Chosen(id)) => {
                if id == *index.id() {
                    detached(&["index"]);
                } else if id == *free.id() {
                    detached(&["stop"]);
                } else if id == *login.id() {
                    toggle_login();
                    login.set_checked(at_login());
                } else if id == *quit.id() {
                    *control_flow = ControlFlow::Exit;
                    return;
                } else if let Some((_, key)) = shown.iter().find(|(known, _)| *known == id) {
                    memory.show(key);
                }
            }
            Event::LoopDestroyed => memory.forget_copies(),
            _ => {}
        }
        if let Some(e) = failure.take() {
            eprintln!("kept: the mark could not be placed in the bar: {e}");
            *control_flow = ControlFlow::ExitWithCode(1);
            return;
        }
        if looked {
            looked = false;
            let figures = figures(&mut memory);
            // A lone ampersand marks a shortcut key in these menus, and is not shown.
            notes.set_text(figures.notes.replace('&', "&&"));
            last.set_text(figures.last);
            while read.remove_at(0).is_some() {}
            shown.clear();
            for (name, key) in memory.recent(5) {
                let item = MenuItem::new(name.replace('&', "&&"), true, None);
                shown.push((item.id().clone(), key));
                let _ = read.append(&item);
            }
            read.set_enabled(!shown.is_empty());
        }
        *control_flow = ControlFlow::Wait;
        let (Some(t), Some(f)) = (&tray, frame) else { return };
        if Instant::now() >= due {
            // A search lasts less than the wave: it always goes to its end.
            if f == FRAMES && !(working && still_working()) {
                (frame, working) = (None, false);
                let _ = t.set_icon_with_as_template(Some(rest.clone()), true);
                return;
            }
            let (dark, still) = bar(t);
            let shown = if still { &steady[usize::from(dark)] } else { &waves[usize::from(dark)][f % FRAMES] };
            let _ = t.set_icon_with_as_template(Some(shown.clone()), false);
            frame = Some(f % FRAMES + 1);
            due = Instant::now() + FRAME;
        }
        *control_flow = ControlFlow::WaitUntil(due);
    })
}

/// It comes back at the next login when it opens at login, and says so.
const QUIT: &str = "Hide until I open it again";

fn at_login() -> bool {
    launch_file().exists()
}

/// The file alone: the mark stays where it is until the next login.
fn toggle_login() {
    let file = launch_file();
    let _ = if file.exists() { std::fs::remove_file(&file) } else { write_launch_file().map_err(std::io::Error::other) };
}

fn launch_file() -> PathBuf {
    if cfg!(target_os = "macos") {
        crate::paths::home().join("Library/LaunchAgents").join(format!("{LABEL}.plist"))
    } else {
        crate::paths::home().join(".config/autostart/kept.desktop")
    }
}

/// A launchd agent on macOS, an XDG autostart entry elsewhere. launchd starts the mark
/// again if it crashes, not when it is hidden on purpose.
fn write_launch_file() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let file = launch_file();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let body = if cfg!(target_os = "macos") {
        let exe = exe.display().to_string().replace('&', "&amp;").replace('<', "&lt;");
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>Label</key><string>{LABEL}</string>\n  <key>ProgramArguments</key><array><string>{exe}</string><string>tray</string></array>\n  <key>RunAtLoad</key><true/>\n  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>\n  <key>ProcessType</key><string>Interactive</string>\n</dict>\n</plist>\n"
        )
    } else {
        format!("[Desktop Entry]\nType=Application\nName=Kept\nExec=\"{}\" tray\nX-GNOME-Autostart-enabled=true\n", exe.display())
    };
    std::fs::write(&file, body).map_err(|e| format!("{}: {e}", file.display()))
}

/// Starts the tray now and at every login.
pub fn install() -> Result<(), String> {
    write_launch_file()?;
    let file = launch_file();
    if cfg!(target_os = "macos") {
        let domain = format!("gui/{}", unsafe { libc::getuid() });
        let launchctl = |args: &[&str]| std::process::Command::new("launchctl").args(args).output();
        let _ = launchctl(&["bootout", &format!("{domain}/{LABEL}")]);
        // launchd takes a moment to forget the previous one.
        let mut refused = String::new();
        for _ in 0..10 {
            match launchctl(&["bootstrap", &domain, &file.display().to_string()]) {
                Ok(o) if o.status.success() => {
                    refused.clear();
                    break;
                }
                Ok(o) => refused = String::from_utf8_lossy(&o.stderr).trim().to_string(),
                Err(e) => refused = e.to_string(),
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        if !refused.is_empty() {
            return Err(format!("the mark will open at the next login, launchd refused it now: {refused}"));
        }
    } else {
        detached(&["tray"]);
    }
    ui::done(&format!("tray starts at login: {}", file.display()));
    Ok(())
}

pub fn uninstall() -> Result<(), String> {
    // Stopped by launchd, the mark does not get to remove them itself.
    Memory::new(root()).forget_copies();
    let file = launch_file();
    if cfg!(target_os = "macos") {
        let domain = format!("gui/{}", unsafe { libc::getuid() });
        let _ = std::process::Command::new("launchctl").args(["bootout", &domain, &file.display().to_string()]).output();
    }
    match std::fs::remove_file(&file) {
        Ok(()) => ui::done(&format!("removed {}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ui::note("the tray was not installed"),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wave_leaves_the_dot_and_widens() {
        let brightest = |ring| (0..FRAMES).max_by(|&a, &b| wave(a, ring).total_cmp(&wave(b, ring))).unwrap();
        assert!(brightest(0) < brightest(1) && brightest(1) < brightest(2), "{} {} {}", brightest(0), brightest(1), brightest(2));
        assert!((0..FRAMES).all(|f| wave(f, 0) >= 0.65), "the dot never goes out");
    }

    #[test]
    fn the_mark_is_drawn_whole_at_rest_and_in_the_colour_asked() {
        let rest = mark(SIZE, [1, 2, 3], None);
        assert_eq!(rest.len(), (SIZE * SIZE * 4) as usize);
        let pixels = rest.as_chunks::<4>().0;
        assert!(pixels.iter().all(|p| p[..3] == [1, 2, 3]));
        let centre = pixels[(SIZE / 2 * SIZE + SIZE / 2) as usize];
        assert_eq!((centre[3], pixels[0][3]), (255, 0), "a full dot, an empty corner");
        let inked = pixels.iter().filter(|p| p[3] > 128).count() as f32 / pixels.len() as f32;
        assert!((0.15..0.45).contains(&inked), "{inked} of the square is inked");
    }

    use kept::store::event::{Content, Kind, Status, Uuid};
    use kept::store::models::Identity;
    use std::os::unix::fs::PermissionsExt;

    fn memory(name: &str) -> Memory {
        let root = std::env::temp_dir().join(format!("kept-tray-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".kept")).unwrap();
        Memory::new(root)
    }

    fn put(key: &str) -> [(Uuid, Kind); 2] {
        let note = Uuid::now();
        [(note, Kind::Move { to: key.into() }), (note, Kind::Put(Content { body: format!("body of {key}"), ..Content::default() }))]
    }

    fn done(memory: Memory) {
        memory.forget_copies();
        std::fs::remove_dir_all(memory.root).unwrap();
    }

    #[test]
    fn the_notes_are_counted_again_after_a_write_and_after_a_new_database() {
        let mut memory = memory("count");
        assert_eq!(memory.notes_label(), "No database yet: run `kept import`");
        assert!(!Store::path(&memory.root).exists(), "looking creates nothing");
        let mut other = Store::open(&memory.root).unwrap();
        other.append(&[put("f/p/one"), put("f/p/two")].concat(), None).unwrap();
        assert_eq!(memory.notes_label(), "2 notes");
        other.append(&[(other.get("f/p/two").unwrap().unwrap().id, Kind::Status(Status::Deleted))], None).unwrap();
        assert_eq!(memory.notes_label(), "1 note");
        drop(other);
        memory.held = None;
        std::fs::remove_file(Store::path(&memory.root)).unwrap();
        assert_eq!(memory.count(), Ok(None));
        // With its copies: next to them, a new memory is refused.
        std::fs::remove_dir_all(memory.root.join("backups")).unwrap();
        Store::open(&memory.root).unwrap();
        assert_eq!(memory.count(), Ok(Some((0, 1.0))));
        done(memory);
    }

    #[test]
    fn a_first_reading_is_said_as_long_as_it_lasts() {
        let mut memory = memory("reading");
        let mut other = Store::open(&memory.root).unwrap();
        other.append(&[put("f/p/one"), put("f/p/two"), put("f/p/three")].concat(), None).unwrap();
        let model = other.model(&Identity { name: "m".into(), weights: "w".into(), before: "b".into(), dim: 1, dir: "".into() }).unwrap();
        other.answer_with(model, 450).unwrap();
        let texts: Vec<u128> = other.passages_since(0).unwrap().iter().flat_map(|(_, passages)| passages.iter().map(|p| p.hash)).collect();
        let mut read = |text: u128| {
            other.put_vectors(model, &[((false, text), (1.0, vec![1]), Default::default())]).unwrap();
            memory.notes_label()
        };
        let said: Vec<String> = texts.into_iter().map(&mut read).collect();
        assert_eq!(said, ["3 notes, 33 % read, answers already", "3 notes, 66 % read, answers already", "3 notes"]);
        done(memory);
    }

    #[test]
    fn a_database_that_cannot_be_opened_is_said_until_it_is_replaced() {
        let mut memory = memory("bad");
        let path = Store::path(&memory.root);
        std::fs::write(&path, "not a database, and long enough to be read as one would be".repeat(4)).unwrap();
        let said = memory.notes_label();
        assert!(said.starts_with("kept.db is not a database"), "{said}");
        assert!(memory.recent(5).is_empty());
        std::fs::remove_file(&path).unwrap();
        Store::open(&memory.root).unwrap();
        // The version of the schema, in the header of the file.
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[60..64].copy_from_slice(&99u32.to_be_bytes());
        std::fs::write(&path, bytes).unwrap();
        memory.held = None;
        let said = memory.notes_label();
        assert!(said.starts_with("kept.db was written by a newer version"), "{said}");
        done(memory);
    }

    #[test]
    fn a_note_read_is_opened_as_a_private_copy_whatever_its_name() {
        let mut memory = memory("copy");
        let long = format!("f/p/{}", "n".repeat(400));
        let keys = ["f/p/plain", "f/q/plain", "f/p/..", "f/p/.hidden", "f/p/a b'; rm -rf ~\t&_", long.as_str()];
        Store::open(&memory.root).unwrap().append(&keys.map(put).concat(), None).unwrap();
        let mut store = Store::open(&memory.root).unwrap();
        for (at, key) in (1..).zip(keys) {
            let id = store.get(key).unwrap().unwrap().id;
            store.put_read(at, id).unwrap();
        }
        let recent = memory.recent(10);
        assert_eq!(recent.iter().map(|(_, key)| key.as_str()).collect::<Vec<_>>(), keys.iter().rev().copied().collect::<Vec<_>>());

        for key in keys {
            let file = memory.copy(key).unwrap();
            assert_eq!(file.parent(), Some(memory.copies.as_path()), "{key}");
            let name = file.file_name().unwrap().to_str().unwrap();
            assert!(!name.starts_with('.') && name.len() < 255, "{name}");
            let text = std::fs::read_to_string(&file).unwrap();
            assert!(text.starts_with("A copy to read: `kept edit ") && text.contains(&format!("body of {key}")), "{text}");
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&file), mode(&memory.copies)), (0o600, 0o700));
        }
        let first_line = |m: &mut Memory, key| std::fs::read_to_string(m.copy(key).unwrap()).unwrap().lines().next().unwrap().to_string();
        assert!(first_line(&mut memory, "f/p/plain").contains("`kept edit plain --project f/p`"));
        assert!(first_line(&mut memory, keys[4]).contains("`kept edit 'a b'\\''; rm -rf ~ &_'`"), "{}", first_line(&mut memory, keys[4]));

        // A link put where the copy goes is replaced, not followed.
        let file = memory.copy("f/p/plain").unwrap();
        let target = memory.root.join("target");
        std::fs::write(&target, "untouched").unwrap();
        std::fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&target, &file).unwrap();
        memory.copy("f/p/plain").unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched");
        memory.forget_copies();
        assert!(!memory.copies.exists());
        done(memory);
    }

    #[test]
    fn a_time_reads_like_a_person_says_it() {
        assert_eq!([5, 130, 7300, 200_000].map(ago), ["just now", "2 min ago", "2 h ago", "2 d ago"]);
    }
}
