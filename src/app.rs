use crate::{
    ink::clean,
    integrations as io_actions,
    media::Media,
    menu::{Action, Kind, Menu},
    nav::{Search, remap},
    render::{Document, Renderer},
    runtime::{self, Events, Size, Terminal, Wake, enabled, number},
    screen::{Follow, Screen, Selection, View},
};
use crossterm::event::{
    self, Event, KeyCode as Key, KeyEvent, KeyEventKind, KeyModifiers as Mods, MouseButton,
    MouseEvent, MouseEventKind as Mouse,
};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};
use unicode_segmentation::UnicodeSegmentation;
const SECOND: Duration = Duration::from_secs(1);

struct Job {
    key: u64,
    source: String,
    size: Size,
    dark: bool,
}
impl Job {
    fn start(self, path: PathBuf, wake: Wake) -> Receiver<(u64, Media)> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let media = Media::prepare(
                &self.source,
                &path,
                self.size.image_width,
                self.size.rows,
                true,
                self.dark,
            );
            let _ = tx.send((self.key, media));
            wake.ring();
        });
        rx
    }
}
#[derive(Default)]
struct Jobs {
    key: Option<u64>,
    running: Option<Receiver<(u64, Media)>>,
    next: Option<Job>,
}
impl Jobs {
    fn request(&mut self, path: &Path, source: &str, view: &mut View, wake: &Wake, force: bool) {
        let enabled = enabled(
            "MDW_IMAGES",
            std::env::var_os("TMUX").is_none()
                && (["REX_BLOCK", "GHOSTTY_RESOURCES_DIR", "KITTY_WINDOW_ID"]
                    .iter()
                    .any(|k| std::env::var_os(k).is_some())
                    || matches!(
                        std::env::var("TERM_PROGRAM").as_deref(),
                        Ok("ghostty" | "Rex" | "kitty")
                    )
                    || std::env::var("TERM")
                        .is_ok_and(|s| s.contains("kitty") || s.contains("ghostty"))),
        );
        if !Media::should_prepare(source, enabled) {
            self.key = None;
            self.next = None;
            view.media = Media::default();
            return;
        }
        let mut hash = DefaultHasher::new();
        (view.size.image_width, view.size.rows, view.dark).hash(&mut hash);
        {
            let mut diagram = false;
            for (i, s) in source.lines().enumerate() {
                if ["```", "~~~"]
                    .iter()
                    .any(|p| s.trim_start().starts_with(*p))
                {
                    diagram = !diagram && s.contains("mermaid")
                }
                if diagram
                    || s.contains("![")
                    || s.contains('<')
                    || s.contains("```")
                    || s.contains("~~~")
                {
                    (i, s).hash(&mut hash)
                }
            }
        }
        let key = hash.finish();
        if self.key == Some(key) && !force {
            return;
        }
        self.key = Some(key);
        view.media = Media::default();
        let job = Job {
            key,
            source: source.into(),
            size: view.size,
            dark: view.dark,
        };
        if self.running.is_some() {
            self.next = Some(job);
            return;
        }
        let rx = job.start(path.into(), wake.clone());
        // Small local images generally finish within this budget. Slow remote,
        // conversion and Mermaid jobs must never hold the first text frame.
        match rx.recv_timeout(Duration::from_millis(3)) {
            Ok((_, media)) => view.media = media,
            Err(mpsc::RecvTimeoutError::Timeout) => self.running = Some(rx),
            _ => {}
        }
    }
    fn take(&mut self, path: &Path, wake: &Wake) -> Option<Media> {
        let ready = match self.running.as_ref()?.try_recv() {
            Ok((k, m)) if Some(k) == self.key => Some(m),
            Err(mpsc::TryRecvError::Empty) => return None,
            _ => None,
        };
        self.running = self
            .next
            .take()
            .map(|job| job.start(path.to_owned(), wake.clone()));
        ready
    }
}

struct App {
    path: PathBuf,
    source: String,
    renderer: Renderer,
    v: View,
    screen: Screen,
    jobs: Jobs,
    wake: Wake,
    keys: runtime::ScrollStep,
    wheel: runtime::ScrollStep,
    quit: bool,
    dirty: bool,
    last_position: usize,
    save_due: Option<Instant>,
    resize_repaint: Option<Instant>,
    empty_retry: bool,
    restore_pending: Option<usize>,
    pending_tail: bool,
}
impl App {
    fn new(path: PathBuf, events: &Events) -> io::Result<Self> {
        let (source, clipped) = runtime::read(&path)?;
        let size = Size::tty();
        let dark = runtime::dark();
        let offset = if enabled("MDW_RESTORE", true) {
            io_actions::load_offset(&path)
        } else {
            0
        };
        let mut renderer = Renderer::new(&path);
        let mut v = View {
            file: clean(&path.file_name().unwrap_or_default().to_string_lossy()).into_owned(),
            size,
            dark,
            doc: Document::default(),
            offset,
            focus: enabled("MDW_FOCUS", false),
            follow: if enabled("MDW_LIVE", false) {
                Follow::Live
            } else {
                Follow::AtEnd
            },
            clipped,
            media: Media::default(),
            changed: Default::default(),
            expire: None,
            menu: None,
            search: Search::default(),
            editing: None,
            message: None,
            selection: None,
            zoom: None,
        };
        let mut jobs = Jobs::default();
        jobs.request(&path, &source, &mut v, &events.wake, false);
        v.doc = renderer.render(&source, size.width, dark, &v.media);
        if v.follow == Follow::Live {
            v.offset = v.max()
        }
        v.clamp();
        Ok(Self {
            path,
            source,
            renderer,
            restore_pending: (jobs.running.is_some() && offset > 0 && v.follow != Follow::Live)
                .then_some(offset),
            pending_tail: false,
            v,
            screen: Screen::default(),
            jobs,
            wake: events.wake.clone(),
            keys: runtime::ScrollStep::new(1.5),
            wheel: runtime::ScrollStep::new(1.5),
            quit: false,
            dirty: true,
            last_position: offset,
            save_due: None,
            resize_repaint: None,
            empty_retry: false,
        })
    }
    fn notice(&mut self, message: impl ToString) {
        self.v.message = Some((message.to_string(), Instant::now() + SECOND * 3));
        self.dirty = true
    }
    fn save(&mut self) {
        if enabled("MDW_RESTORE", true)
            && self.restore_pending.is_none()
            && self.last_position != self.v.offset
            && !self.source.is_empty()
        {
            self.last_position = self.v.offset;
            let _ = io_actions::save_offset(&self.path, self.v.offset);
        }
        self.save_due = None;
    }
    fn repaint(&mut self) -> io::Result<()> {
        if self.dirty {
            self.v.clamp();
            if self.v.offset != self.last_position {
                self.save_due = Some(Instant::now() + Duration::from_millis(350))
            }
            self.screen.paint(&mut self.v)?;
            self.dirty = false
        }
        Ok(())
    }
    fn replace(&mut self, new_source: Option<String>) {
        let source = new_source.as_deref().unwrap_or(&self.source);
        let next = self
            .renderer
            .render(source, self.v.size.width, self.v.dark, &self.v.media);
        let end = self.v.follow == Follow::Live
            || (self.v.follow == Follow::AtEnd
                && self.v.max() > 0
                && self.v.offset >= self.v.max()
                && new_source.is_some());
        let mapped = remap(&self.v.doc, &next, &self.source, source, self.v.offset);
        self.v.doc = next;
        self.v.offset = if end {
            self.v.max()
        } else {
            mapped.offset.min(self.v.max())
        };
        self.v.selection = None;
        if let Some(src) = new_source {
            if src != self.source
                && self
                    .v
                    .menu
                    .as_ref()
                    .is_some_and(|m| m.kind != Kind::Commands)
            {
                self.v.menu = None;
                self.notice("File changed · reopen the menu");
            }
            self.source = src;
            self.v.changed = mapped.lines;
            self.v.expire = (!self.v.changed.is_empty()).then(|| Instant::now() + SECOND * 6);
        }
        if let Some(m) = &mut self.v.menu {
            m.reflow(&self.v.doc)
        }
        if self.jobs.key.is_none() {
            self.restore_pending = None;
            self.pending_tail = false
        }
        if end && self.jobs.running.is_some() {
            self.pending_tail = true
        }
        self.v.search.update(&self.v.doc, self.v.offset);
        if let Some((saved, initial)) = &mut self.v.editing {
            *initial = (*initial).min(self.v.doc.rows.len() - 1);
            saved.update(&self.v.doc, *initial);
        }
        self.dirty = true
    }
    fn reload(&mut self, force: bool) -> io::Result<bool> {
        let (next, clipped) = runtime::read(&self.path)?;
        if !next.is_empty() {
            self.empty_retry = false
        }
        if !force && next == self.source && clipped == self.v.clipped {
            return Ok(true);
        }
        if !force && next.is_empty() && !self.source.is_empty() && !self.empty_retry {
            self.empty_retry = true;
            return Ok(false);
        }
        self.empty_retry = false;
        self.v.clipped = clipped;
        self.screen.close_zoom(&mut self.v);
        if force {
            self.screen.clear_images();
            self.renderer = Renderer::new(&self.path)
        }
        self.jobs
            .request(&self.path, &next, &mut self.v, &self.wake, force);
        self.replace(Some(next));
        Ok(true)
    }
    // The terminal can lose a frame without changing its final cell count.
    // Replay the view, including any selection or dialog, without reloading it.
    fn restore_frame(&mut self) {
        self.resize(Size::tty(), self.v.dark);
        self.screen.replay();
        self.dirty = true;
    }
    fn resize(&mut self, size: Size, dark: bool) {
        let old = self.v.size;
        let theme = dark != self.v.dark;
        if old == size && !theme {
            return;
        }
        let tail = self.v.max() > 0 && self.v.offset == self.v.max();
        self.v.size = size;
        self.v.dark = dark;
        self.screen.invalidate();
        if self.v.zoom.is_none() {
            self.jobs
                .request(&self.path, &self.source, &mut self.v, &self.wake, false);
        }
        if theme || old.width != size.width || self.v.media.has_images() || self.jobs.key.is_some()
        {
            self.replace(None)
        }
        if (tail && self.v.follow == Follow::AtEnd) || self.v.follow == Follow::Live {
            self.v.offset = self.v.max()
        }
        self.dirty = true;
    }
    fn scroll(&mut self, delta: isize) {
        self.v.offset = self.v.offset.saturating_add_signed(delta).min(self.v.max());
        if delta < 0 {
            self.v.follow = Follow::Paused
        } else if delta > 0 && self.v.offset == self.v.max() && self.v.follow == Follow::Paused {
            self.v.follow = Follow::AtEnd
        }
        self.v.selection = None;
        self.dirty = true
    }
    fn tick(&mut self, dir: f64) {
        let delta = self.keys.delta(dir > 0.);
        self.scroll(delta)
    }
    fn show_menu(&mut self, kind: Kind) -> io::Result<()> {
        let (links, missing) = if kind == Kind::Links {
            io_actions::links(&self.path)?
        } else {
            (vec![], 0)
        };
        let menu = Menu::new(kind, &self.v.doc, links, self.v.offset);
        if menu.is_empty() {
            self.notice(match kind {
                Kind::Links if missing > 0 => format!("No local matches · {missing} unresolved"),
                Kind::Links => "No linked Markdown files".into(),
                Kind::Tasks => "No tasks in this document".into(),
                _ => "No headings in this document".into(),
            });
        } else {
            self.v.menu = Some(menu)
        }
        Ok(())
    }
    fn action(&mut self, action: Action, terminal: &mut Terminal) -> io::Result<()> {
        match action {
            Action::Jump(row) => {
                self.v.offset = row;
                self.v.follow = Follow::Paused
            }
            Action::Copy(start, end) => {
                if self.v.clipped && end == usize::MAX {
                    return Err(io::Error::other("Section may be truncated"));
                }
                let text = io_actions::section_text(&self.source, start, end);
                io_actions::clipboard(&text)?;
                self.notice("Section copied")
            }
            Action::Toggle(line) => {
                if self.v.clipped {
                    return Err(io::Error::other("Task edits require the entire file"));
                }
                io_actions::toggle_task(&self.path, &self.source, line)?;
                self.reload(false)?;
                self.notice("Task updated")
            }
            Action::Open(path) => self.notice(io_actions::open_split(&path)?),
            Action::Command(c) => self.command(c, terminal)?,
        }
        Ok(())
    }
    fn jump_hit(&mut self) {
        if let Some(row) = self.v.search.active() {
            self.v.offset = row.saturating_sub(self.v.page() / 3).min(self.v.max());
            self.v.follow = Follow::Paused;
        }
    }
    fn query(&mut self, s: &str) {
        let s = clean(s);
        let input = s.chars().take(256).collect::<String>();
        if let Some(menu) = &mut self.v.menu {
            if menu.query.len() < 1024 {
                menu.query.push_str(&input);
                menu.update()
            }
        } else if let Some((_, origin)) = &self.v.editing {
            if self.v.search.query.len() < 1024 {
                self.v.search.query.push_str(&input)
            }
            self.v.search.update(&self.v.doc, *origin);
            if self.v.search.query.is_empty() {
                self.v.offset = *origin
            } else {
                self.jump_hit()
            }
        }
    }
    fn dialog(&mut self, key: Key, terminal: &mut Terminal) -> io::Result<()> {
        match key {
            Key::Esc => {
                self.v.menu = None;
                if let Some((search, origin)) = self.v.editing.take() {
                    self.v.search = search;
                    self.v.offset = origin
                }
            }
            Key::Enter => {
                if let Some(m) = self.v.menu.take()
                    && let Some(a) = m.action()
                {
                    self.action(a, terminal)?
                } else {
                    self.v.editing = None
                }
            }
            Key::Down | Key::Up | Key::PageDown | Key::PageUp | Key::Tab | Key::BackTab => {
                let back = matches!(key, Key::Up | Key::PageUp | Key::BackTab);
                if let Some(menu) = &mut self.v.menu {
                    let step = if matches!(key, Key::PageDown | Key::PageUp) {
                        5
                    } else {
                        1
                    };
                    menu.step(if back { -step } else { step })
                } else {
                    self.v.search.advance(back);
                    self.jump_hit()
                }
            }
            Key::Backspace => {
                let q = if let Some(menu) = &mut self.v.menu {
                    &mut menu.query
                } else {
                    &mut self.v.search.query
                };
                if let Some((i, _)) = q.grapheme_indices(true).next_back() {
                    q.truncate(i)
                }
                self.query("");
            }
            Key::Char(c) => self.query(&c.to_string()),
            _ => {}
        }
        Ok(())
    }
    fn external(&mut self, terminal: &mut Terminal, editor: bool) -> io::Result<()> {
        self.screen.suspend(&mut self.v);
        terminal.drain();
        terminal.leave();
        let result = if editor {
            let at = self.v.offset;
            let line = self
                .v
                .doc
                .headings
                .iter()
                .find(|h| h.row >= at && h.row < at + self.v.page() / 2)
                .or_else(|| self.v.doc.section(at))
                .map_or(self.v.line(), |h| h.line);
            io_actions::edit(&self.path, line + 1)
        } else {
            signal_hook::low_level::raise(libc::SIGTSTP)
        };
        terminal.resume()?;
        terminal.drain();
        self.resize(Size::tty(), runtime::dark());
        self.reload(true)?;
        result
    }
    fn command(&mut self, c: char, terminal: &mut Terminal) -> io::Result<()> {
        let page = self.v.page() as isize;
        match c {
            'q' | 'Q' => self.quit = true,
            '?' | 'h' => self.show_menu(Kind::Commands)?,
            't' | 'T' => self.show_menu(Kind::Contents)?,
            'c' | 'C' => self.show_menu(Kind::Copy)?,
            'x' | 'X' => self.show_menu(Kind::Tasks)?,
            'l' | 'L' => self.show_menu(Kind::Links)?,
            'r' | 'R' => {
                self.reload(true)?;
                self.notice("Reloaded")
            }
            'e' | 'E' => self.external(terminal, true)?,
            'o' | 'O' => io_actions::open_gui(&self.path)?,
            'g' => {
                self.v.offset = 0;
                self.v.follow = Follow::Paused
            }
            'G' => {
                self.v.offset = self.v.max();
                if self.v.follow == Follow::Paused {
                    self.v.follow = Follow::AtEnd
                }
            }
            'j' => self.tick(1.),
            'k' => self.tick(-1.),
            ' ' | 'f' => self.scroll(page),
            'b' => self.scroll(-page),
            'd' => self.scroll((page / 2).max(1)),
            'u' => self.scroll(-(page / 2).max(1)),
            'F' | 'i' => {
                let end = self.v.follow != Follow::Paused
                    && self.v.max() > 0
                    && self.v.offset == self.v.max();
                self.v.focus = !self.v.focus;
                if end {
                    self.v.offset = self.v.max()
                }
            }
            'w' | 'W' => {
                if self.v.follow == Follow::Live {
                    self.v.follow = Follow::Paused;
                    self.notice("Live mode off")
                } else {
                    self.v.follow = Follow::Live;
                    self.v.offset = self.v.max()
                }
            }
            '/' => self.v.editing = Some((std::mem::take(&mut self.v.search), self.v.offset)),
            'n' | 'N' => {
                self.v.search.advance(c == 'N');
                self.jump_hit()
            }
            'z' | 'Z' => {
                let target = self.v.doc.rows[self.v.offset..]
                    .iter()
                    .take(self.v.page())
                    .find(|r| r.media)
                    .map_or_else(|| self.v.line(), |r| r.line);
                self.v.zoom = self.v.media.zoom(target);
                if self.v.zoom.is_none() {
                    self.notice(if self.jobs.running.is_some() {
                        "Preparing images"
                    } else {
                        "No inline images"
                    })
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn mouse(&mut self, m: MouseEvent) {
        let mouse_row = m.row as usize;
        let row = (self.v.offset + mouse_row.min(self.v.page() - 1)).min(self.v.doc.rows.len() - 1);
        let point = (row, (m.column as usize).saturating_sub(self.v.size.x));
        match m.kind {
            Mouse::ScrollDown | Mouse::ScrollUp => {
                let delta = self.wheel.delta(m.kind == Mouse::ScrollDown);
                self.scroll(delta)
            }
            Mouse::Down(MouseButton::Left) => {
                self.v.selection = Some(Selection {
                    anchor: point,
                    end: point,
                    dragging: true,
                })
            }
            Mouse::Drag(MouseButton::Left) => {
                if let Some(sel) = &mut self.v.selection
                    && sel.dragging
                {
                    sel.end = point
                }
            }
            Mouse::Up(MouseButton::Left) => {
                if let Some(sel) = &mut self.v.selection
                    && sel.dragging
                {
                    sel.dragging = false;
                    sel.end = point;
                    if sel.anchor == point {
                        if mouse_row < self.v.page() {
                            self.v.media.preview_row(&self.v.doc.rows[row].ansi);
                        }
                        self.v.selection = None;
                    } else {
                        let text = sel.text(&self.v.doc);
                        if !text.is_empty()
                            && let Err(e) = io_actions::clipboard(&text)
                        {
                            self.notice(e)
                        }
                    }
                }
            }
            _ => {}
        }
        self.dirty = true;
    }
    fn handle(&mut self, ev: Event, term: &mut Terminal) -> io::Result<()> {
        match ev {
            Event::FocusGained | Event::FocusLost => {
                if matches!(ev, Event::FocusGained) {
                    self.restore_frame();
                }
                return Ok(());
            }
            Event::Resize(_, _) => {
                self.restore_frame();
                // Rex can finish reattaching a background pane after the PTY
                // resize. Coalesce a drag into one final replay, then stay idle.
                if std::env::var_os("REX_BLOCK").is_some() {
                    self.resize_repaint = Some(Instant::now() + Duration::from_millis(150));
                }
                return Ok(());
            }
            Event::Key(KeyEvent {
                kind: KeyEventKind::Release,
                ..
            }) => return Ok(()),
            _ => {}
        }
        if matches!(&ev,Event::Key(k) if !matches!(k.code,Key::Char('q'|'Q')))
            || matches!(ev, Event::Mouse(_))
        {
            self.restore_pending = None;
            self.pending_tail = false;
        }
        self.dirty = true;
        self.v.message = None;
        if let Some(zoom) = &mut self.v.zoom {
            let key = match ev {
                Event::Key(k) => match k.code {
                    Key::Char(c) => c.to_string(),
                    other => format!("{other:?}"),
                },
                Event::Mouse(m) => match m.kind {
                    Mouse::ScrollDown => "WheelDown".into(),
                    Mouse::ScrollUp => "WheelUp".into(),
                    _ => return Ok(()),
                },
                _ => return Ok(()),
            };
            if !zoom.key(&key, &self.v.media) {
                self.screen.close_zoom(&mut self.v);
                self.jobs
                    .request(&self.path, &self.source, &mut self.v, &self.wake, false);
                self.replace(None);
            }
            return Ok(());
        }
        if let Event::Mouse(m) = ev {
            if self.v.menu.is_none() && self.v.editing.is_none() {
                self.mouse(m);
            }
            return Ok(());
        }
        self.v.selection = None;
        if let Event::Paste(text) = &ev {
            self.query(text);
            return Ok(());
        }
        let Event::Key(k) = ev else { return Ok(()) };
        let ctrl = k.modifiers.contains(Mods::CONTROL);
        if ctrl && k.code == Key::Char('z') {
            return self.external(term, false);
        }
        let dialog = self.v.menu.is_some() || self.v.editing.is_some();
        if dialog {
            let key = if ctrl && k.code == Key::Char('c') {
                Key::Esc
            } else {
                k.code
            };
            return self.dialog(key, term);
        }
        if ctrl {
            return match k.code {
                Key::Char('c' | 'l') => self.command('r', term),
                _ => Ok(()),
            };
        }
        match k.code {
            Key::Esc => self.v.search = Search::default(),
            Key::Char(c) => self.command(c, term)?,
            Key::Up => self.tick(-1.),
            Key::Down => self.tick(1.),
            Key::Home => self.command('g', term)?,
            Key::End => self.command('G', term)?,
            Key::PageUp => self.command('b', term)?,
            Key::PageDown => self.command(' ', term)?,
            Key::F(1) => self.show_menu(Kind::Commands)?,
            _ => {}
        }
        Ok(())
    }
    fn drive(&mut self, events: &mut Events, term: &mut Terminal) -> io::Result<()> {
        self.repaint()?;
        let mut checkpoint = Instant::now() + SECOND * 5;
        let mut pending = None;
        let mut attempts = 0;
        while !events.quit() && !self.quit {
            if events.changed() && pending.is_none() {
                pending = Some(Instant::now() + Duration::from_millis(12))
            }
            if pending.is_some_and(|at| Instant::now() >= at) && self.v.zoom.is_none() {
                pending = None;
                match self.reload(false) {
                    Ok(true) => attempts = 0,
                    Ok(false) => pending = Some(Instant::now() + Duration::from_millis(120)),
                    Err(_) if attempts < 3 => {
                        pending = Some(Instant::now() + Duration::from_millis(80));
                        attempts += 1
                    }
                    Err(e) => self.notice(format!("Waiting for file · {e}")),
                }
            }
            if let Some(media) = self.jobs.take(&self.path, &self.wake) {
                self.v.media = media;
                self.replace(None);
                if let Some(pos) = self.restore_pending.take() {
                    self.v.offset = pos.min(self.v.max())
                }
                if self.pending_tail {
                    self.v.offset = self.v.max();
                    self.pending_tail = false
                }
            }
            if Instant::now() >= checkpoint {
                checkpoint = Instant::now() + SECOND * 5;
                self.resize(Size::tty(), runtime::dark())
            }
            // Keep up with wheel bursts but bound one batch so writes and
            // resize events cannot starve behind continuous scrolling.
            for _ in 0..96 {
                if self.quit || !event::poll(Duration::ZERO)? {
                    break;
                }
                let ev = event::read()?;
                if let Err(e) = self.handle(ev, term) {
                    self.notice(e)
                }
                self.v.clamp()
            }
            if self.v.expire.is_some_and(|t| t <= Instant::now()) {
                self.v.changed.clear();
                self.v.expire = None;
                self.dirty = true
            }
            if self
                .v
                .message
                .as_ref()
                .is_some_and(|(_, t)| *t <= Instant::now())
            {
                self.v.message = None;
                self.dirty = true
            }
            if self.save_due.is_some_and(|t| t <= Instant::now()) {
                self.save()
            }
            if self.quit {
                break;
            }
            if self.resize_repaint.is_some_and(|t| t <= Instant::now()) {
                self.resize_repaint = None;
                self.restore_frame();
            }
            self.repaint()?;
            let due = [
                Some(checkpoint),
                self.resize_repaint,
                pending.filter(|_| self.v.zoom.is_none()),
                self.v.expire,
                self.save_due,
                self.v.message.as_ref().map(|(_, t)| *t),
            ]
            .into_iter()
            .flatten()
            .min()
            .unwrap();
            events.wait(due)?;
        }
        Ok(())
    }
}

pub fn interactive(path: PathBuf) -> io::Result<()> {
    let mut events = Events::new(&path, true)?;
    let mut app = App::new(path, &events)?;
    let mut term = Terminal::enter()?;
    let result = app.drive(&mut events, &mut term);
    app.screen.suspend(&mut app.v);
    term.leave();
    app.save();
    result
}

pub fn print_doc(path: PathBuf, plain: bool, follow: bool) -> io::Result<()> {
    use std::io::Write;
    let mut events = if follow {
        Some(Events::new(&path, false)?)
    } else {
        None
    };
    let mut renderer = Renderer::new(&path);
    let dark = runtime::dark();
    let w = number("MDW_COLS", number("MDW_MAX_COLS", 88))
        .saturating_sub(number("MDW_MARGIN", 0))
        .clamp(1, 4096);
    let mut last = None;
    loop {
        match runtime::read(&path) {
            Ok((source, clipped)) if last.as_ref() != Some(&source) => {
                let doc = renderer.render(&source, w, dark, &Media::default());
                let mut out = io::stdout().lock();
                if clipped {
                    writeln!(out, "[Truncated at MDW_MAX_BYTES]")?
                }
                for row in doc.rows {
                    let s = if plain { &row.text } else { &row.ansi };
                    writeln!(out, "{}", s.trim_end())?
                }
                out.flush()?;
                last = Some(source);
            }
            Ok(_) => {}
            // An editor can move the old file away before writing the new one.
            Err(e) if last.is_some() && e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let Some(ev) = &mut events else { break };
        while !ev.quit() && !ev.changed() {
            ev.wait(Instant::now() + SECOND * 3)?
        }
        if ev.quit() {
            break;
        }
        std::thread::sleep(Duration::from_millis(12));
    }
    Ok(())
}
