use crate::{
    ink::*,
    media::{Media, TerminalImages, Zoom},
    menu::Menu,
    nav::Search,
    render::Document,
    runtime::{Size, write_screen},
};
use std::{collections::HashSet, fmt::Write as _, io, time::Instant};
use unicode_segmentation::UnicodeSegmentation;

pub type Point = (usize, usize);
pub struct Selection {
    pub anchor: Point,
    pub end: Point,
    pub dragging: bool,
}
impl Selection {
    pub fn segment(&self, row: usize, text: &str) -> Option<(usize, usize)> {
        if self.anchor == self.end {
            return None;
        }
        let (a, b) = (self.anchor.min(self.end), self.anchor.max(self.end));
        if row < a.0 || row > b.0 {
            return None;
        }
        let x1 = if row == a.0 { a.1 } else { 0 };
        let x2 = if row == b.0 { b.1 } else { usize::MAX };
        let mut start = text.len();
        let mut end = 0;
        let mut col = 0;
        for (i, s) in text.grapheme_indices(true) {
            if col > x2 {
                break;
            }
            col += width(s);
            if col > x1 {
                start = start.min(i);
                end = i + s.len()
            }
        }
        (end >= start).then_some((start, end))
    }
    pub fn text(&self, doc: &Document) -> String {
        let (a, b) = (self.anchor.min(self.end), self.anchor.max(self.end));
        let mut text = String::new();
        for row in a.0..=b.0 {
            if let Some(r) = doc.rows.get(row)
                && !r.media
            {
                let s = self
                    .segment(row, &r.text)
                    .map_or("", |(start, end)| &r.text[start..end]);
                if row != a.0 {
                    text.push_str(r.join.unwrap_or("\n"))
                }
                text.push_str(s.trim())
            }
        }
        text.trim().to_owned()
    }
}
/// Keep following the end when reading at the bottom. Pausing
/// explicitly must hold the current paragraph even on the last page.
#[derive(Copy, Clone, Eq, PartialEq)]
pub enum Follow {
    AtEnd,
    Live,
    Paused,
}

pub struct View {
    pub file: String,
    pub size: Size,
    pub dark: bool,
    pub doc: Document,
    pub offset: usize,
    pub focus: bool,
    pub follow: Follow,
    pub clipped: bool,
    pub media: Media,
    pub changed: HashSet<usize>,
    pub expire: Option<Instant>,
    pub menu: Option<Menu>,
    pub search: Search,
    pub editing: Option<(Search, usize)>,
    pub message: Option<(String, Instant)>,
    pub selection: Option<Selection>,
    pub zoom: Option<Zoom>,
}
impl View {
    pub fn page(&self) -> usize {
        let footer = !self.focus || self.editing.is_some() || self.clipped;
        let reserved = if !footer {
            0
        } else if self.size.rows >= 14 {
            2
        } else {
            1
        };
        self.size.rows.saturating_sub(reserved).max(1)
    }
    pub fn max(&self) -> usize {
        self.doc.rows.len().saturating_sub(self.page())
    }
    pub fn clamp(&mut self) {
        self.offset = self.offset.min(self.max())
    }
    pub fn line(&self) -> usize {
        self.doc.rows.get(self.offset).map_or(0, |r| r.line)
    }
    fn footer(&self, ink: Ink) -> String {
        let w = self.size.width;
        if let Some((msg, _)) = &self.message {
            return paint(ink.accent, &ellipsis(&clean(msg), w));
        }
        let pct = (self.offset * 100).checked_div(self.max()).unwrap_or(100);
        let hit = self.search.current + usize::from(!self.search.hits.is_empty());
        let search = self.editing.is_some() || !self.search.query.is_empty();
        let right = if search {
            format!("{hit}/{}", self.search.hits.len())
        } else if self.clipped {
            "Truncated".into()
        } else if self.follow == Follow::Live {
            format!("Live  {pct}%")
        } else {
            format!("{pct}%")
        };
        if width(&right) + 2 > w {
            return paint(ink.dim, &ellipsis(&right, w));
        }
        let max = w - width(&right) - 2;
        let mut left = self.file.clone();
        if search {
            left = format!(
                "/{}{}",
                self.search.query,
                if self.editing.is_some() { "▏" } else { "" }
            )
        } else if let Some(h) = self.doc.section(self.offset)
            && h.row < self.offset
            && h.level > 1
            && max > width(&left) + 10
        {
            left.push_str("  ·  ");
            left.push_str(&h.name)
        }
        let left = ellipsis(&left, max);
        let space = " ".repeat(w - width(&left) - width(&right));
        format!(
            "{0}{left}{space}{1}{right}{RESET}",
            if search { ink.link } else { ink.dim },
            if self.follow == Follow::Live && !search {
                ink.link
            } else {
                ink.dim
            }
        )
    }
    fn content(&self, row: usize, ink: Ink) -> String {
        let Some(r) = self.doc.rows.get(row) else {
            return String::new();
        };
        if r.media && r.text.is_empty() {
            return format!(
                "{}{}",
                " ".repeat((self.size.cols - self.size.image_width) / 2),
                r.ansi
            );
        }
        if r.text.is_empty() {
            return String::new();
        }
        let mut line = " ".repeat(if r.media {
            (self.size.cols - self.size.image_width) / 2
        } else {
            self.size.x
        });
        let selected = self
            .selection
            .as_ref()
            .and_then(|sel| sel.segment(row, &r.text));
        if let Some((start, end)) = selected {
            line.push_str(&format!(
                "{}{}{}{}{}{}{}",
                ink.body,
                &r.text[..start],
                ink.select,
                &r.text[start..end],
                RESET,
                &r.text[end..],
                RESET
            ))
        } else if !self.search.hits.is_empty() {
            let hits = &self.search.hits;
            let from = hits.partition_point(|h| h.end.0 < row);
            if hits.get(from).is_some_and(|h| h.start.0 <= row) {
                let mut pos = 0;
                for (i, hit) in hits.iter().enumerate().skip(from) {
                    if hit.start.0 > row {
                        break;
                    }
                    let (s, e) = hit.segment(row, &r.text);
                    if s < pos || e > r.text.len() || s >= e {
                        continue;
                    }
                    line.push_str(ink.body);
                    line.push_str(&r.text[pos..s]);
                    if i == self.search.current {
                        line.push_str(ink.search);
                        line.push_str("\x1b[1m")
                    } else {
                        line.push_str("\x1b[4m")
                    }
                    line.push_str(ink.warm);
                    line.push_str(&r.text[s..e]);
                    line.push_str(RESET);
                    pos = e;
                }
                line.push_str(ink.body);
                line.push_str(&r.text[pos..]);
                line.push_str(RESET)
            } else {
                line.push_str(&r.ansi)
            }
        } else {
            line.push_str(&r.ansi)
        }
        if self.changed.contains(&r.line)
            && !self.focus
            && !r.media
            && self.size.x + self.size.width + 1 < self.size.cols
        {
            let _ = write!(
                line,
                "\x1b[{}G{}·{RESET}",
                self.size.x + self.size.width + 1,
                ink.title
            );
        }
        line
    }
    fn frame(&self) -> (Vec<String>, Vec<usize>) {
        let size = self.size;
        let ink = Ink::new(self.dark);
        let mut panel = Vec::new();
        let mut offset = self.offset;
        if let Some(menu) = &self.menu {
            panel = menu.panel(size.width, size.rows, ink);
            offset = menu.preview().unwrap_or(offset);
        } else if !self.focus || self.editing.is_some() || self.message.is_some() || self.clipped {
            if size.rows.saturating_sub(self.page()) >= 2 {
                panel.push(String::new())
            }
            panel.push(self.footer(ink))
        }
        let mut lines = Vec::with_capacity(size.rows);
        let mut visible = Vec::new();
        let available = size.rows.saturating_sub(panel.len());
        for i in offset..offset + available {
            if let Some(r) = self.doc.rows.get(i) {
                visible.push(r.line)
            }
            lines.push(self.content(i, ink));
        }
        for f in panel {
            lines.push(format!("{}{f}", " ".repeat(size.x)))
        }
        (lines, visible)
    }
}

#[derive(Default)]
pub struct Screen {
    old: Vec<String>,
    replay: bool,
    last_offset: usize,
    can_shift: bool,
    mouse: bool,
    title: String,
    images: TerminalImages,
}
impl Screen {
    pub fn replay(&mut self) {
        self.replay = true;
    }
    pub fn invalidate(&mut self) {
        self.old.clear();
        self.can_shift = false;
        self.title.clear()
    }
    pub fn clear_images(&mut self) {
        let mut out = String::new();
        self.images.clear(&mut out);
        let _ = write_screen(&out);
        self.invalidate();
    }
    pub fn close_zoom(&mut self, view: &mut View) {
        if let Some(mut zoom) = view.zoom.take() {
            let mut out = String::new();
            zoom.close(&mut self.images, &mut out);
            let _ = write_screen(&out);
            self.invalidate()
        }
    }
    pub fn suspend(&mut self, view: &mut View) {
        self.close_zoom(view);
        self.clear_images();
        self.mouse = false;
    }
    pub fn paint(&mut self, view: &mut View) -> io::Result<()> {
        let mut out = String::from("\x1b[?2026h");
        let replay = std::mem::take(&mut self.replay);
        if replay {
            out.push_str("\x1b[?25l");
        }
        let title = view
            .doc
            .headings
            .iter()
            .find(|h| h.level == 1)
            .map(|h| h.name.as_str())
            .unwrap_or(&view.file);
        if title != self.title {
            let _ = write!(out, "\x1b]0;{}\x07", ellipsis(&clean(title), 160));
            self.title = title.into();
        }
        // Only capture the mouse for images. Elsewhere the terminal's own
        // selection and scrolling keep working.
        let mouse = view.media.has_images() && view.menu.is_none() && view.editing.is_none();
        if mouse != self.mouse {
            out.push_str(if mouse {
                "\x1b[?1002h\x1b[?1006h"
            } else {
                "\x1b[?1002l\x1b[?1006l"
            });
            self.mouse = mouse;
        }
        let size = view.size;
        if let Some(zoom) = &mut view.zoom {
            out.push_str("\x1b[2J\x1b[H");
            let info = zoom.draw(
                &view.media,
                &mut self.images,
                size.cols,
                size.rows,
                &mut out,
            );
            let _ = write!(
                out,
                "\x1b[{};1H{}{}{RESET}",
                size.rows,
                Ink::new(view.dark).dim,
                ellipsis(&clean(&info), size.cols.saturating_sub(1))
            );
            self.old.clear();
        } else {
            let (lines, visible) = view.frame();
            view.media.sync(&mut self.images, &visible, &mut out);
            let shift = view.offset as isize - self.last_offset as isize;
            let safe = view.menu.is_none()
                && view.editing.is_none()
                && !view.media.has_images()
                && !view.focus
                && view.page() > 2;
            if self.old.len() != lines.len() {
                out.push_str("\x1b[2J");
                self.old.clear()
            } else if !replay
                && safe
                && self.can_shift
                && shift != 0
                && shift.unsigned_abs() < view.page()
            {
                let n = shift.unsigned_abs();
                let page = view.page();
                let _ = write!(
                    out,
                    "\x1b[1;{page}r\x1b[H\x1b[{n}{}\x1b[r",
                    if shift > 0 { "S" } else { "T" }
                );
                if shift > 0 {
                    self.old[..page].rotate_left(n);
                    self.old[page - n..page].fill(String::new());
                } else {
                    self.old[..page].rotate_right(n);
                    self.old[..n].fill(String::new());
                }
            }
            for (i, line) in lines.iter().enumerate() {
                if replay || self.old.get(i) != Some(line) {
                    let _ = write!(out, "\x1b[{};1H{RESET}\x1b[2K{line}{RESET}", i + 1);
                }
            }
            self.old = lines;
            self.last_offset = view.offset;
            self.can_shift = safe;
        }
        out.push_str("\x1b[?2026l");
        write_screen(&out)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copied_words_keep_their_spacing() {
        let s = "A paragraph with extraordinary words on the ridge.\n\nThis sentence  \nhas a hard break.";
        for width in [6, 12, 21, 64] {
            let doc = crate::render::Renderer::new("/x".as_ref()).render(
                s,
                width,
                true,
                &Media::default(),
            );
            let sel = Selection {
                anchor: (0, 0),
                end: (doc.rows.len() - 1, width),
                dragging: false,
            };
            assert_eq!(sel.text(&doc), s.replace("  \n", "\n"));
        }
    }
    #[test]
    fn wide_selection() {
        let sel = Selection {
            anchor: (0, 3),
            end: (0, 1),
            dragging: true,
        };
        let s = "a界`b";
        let (a, b) = sel.segment(0, s).unwrap();
        assert_eq!(&s[a..b], "界`");
    }
}
