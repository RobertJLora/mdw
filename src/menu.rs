use crate::{ink::*, render::Document};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Contents,
    Tasks,
    Copy,
    Links,
    Commands,
}
impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Contents => "Contents",
            Self::Tasks => "Tasks",
            Self::Copy => "Copy section",
            Self::Links => "Linked files",
            Self::Commands => "Commands",
        }
    }
}
#[derive(Clone)]
pub enum Action {
    Jump(usize),
    Toggle(usize),
    Copy(usize, usize),
    Open(PathBuf),
    Command(char),
}
#[derive(Clone)]
struct Item {
    key: String,
    name: String,
    preview: Option<usize>,
    action: Action,
}
pub struct Menu {
    pub kind: Kind,
    pub query: String,
    items: Vec<Item>,
    filtered: Vec<usize>,
    selected: usize,
}

const COMMANDS: &[(char, &str, &str)] = &[
    ('t', "t", "Table of contents"),
    ('/', "/", "Search the document"),
    ('F', "F", "Focus mode"),
    ('w', "w", "Follow live writing"),
    ('x', "x", "Toggle a task"),
    ('c', "c", "Copy a section"),
    ('l', "l", "Open a linked file"),
    ('e', "e", "Edit here"),
    ('o', "o", "Open in editor"),
    ('z', "z", "Zoom an image"),
    ('r', "r", "Reload from disk"),
    ('g', "g", "Go to top"),
    ('G', "G", "Go to end"),
    ('j', "j / k", "Scroll down or up"),
    (' ', "Space / b", "Page down or up"),
    ('d', "d / u", "Half page down or up"),
    ('n', "n / N", "Next or previous match"),
    ('q', "q", "Quit"),
];
impl Menu {
    pub fn new(kind: Kind, doc: &Document, links: Vec<PathBuf>, offset: usize) -> Self {
        let mut items = Vec::new();
        match kind {
            Kind::Contents | Kind::Copy => {
                for (i, h) in doc.headings.iter().enumerate() {
                    let end = doc.headings[i + 1..]
                        .iter()
                        .find(|other| other.level <= h.level)
                        .map_or(usize::MAX, |h| h.line);
                    items.push(Item {
                        key: (i + 1).to_string(),
                        name: format!("{}{}", "  ".repeat(h.level.saturating_sub(1)), h.name),
                        preview: Some(h.row),
                        action: if kind == Kind::Copy {
                            Action::Copy(h.line, end)
                        } else {
                            Action::Jump(h.row)
                        },
                    })
                }
            }
            Kind::Tasks => {
                for (i, t) in doc.tasks.iter().enumerate() {
                    items.push(Item {
                        key: (i + 1).to_string(),
                        name: format!("{}  {}", if t.checked { "✓" } else { "○" }, t.name),
                        preview: Some(t.row),
                        action: Action::Toggle(t.line),
                    })
                }
            }
            Kind::Links => {
                for (i, p) in links.into_iter().enumerate() {
                    let name = p.file_name().unwrap_or_default().to_string_lossy();
                    let parent = p
                        .parent()
                        .and_then(|p| p.file_name())
                        .unwrap_or_default()
                        .to_string_lossy();
                    items.push(Item {
                        key: (i + 1).to_string(),
                        name: format!("{}   {}", clean(&name), clean(&parent)),
                        preview: None,
                        action: Action::Open(p),
                    })
                }
            }
            Kind::Commands => {
                for &(action, key, name) in COMMANDS {
                    items.push(Item {
                        key: key.into(),
                        name: name.into(),
                        preview: None,
                        action: Action::Command(action),
                    })
                }
            }
        }
        let selected = if matches!(kind, Kind::Contents | Kind::Copy) {
            items
                .partition_point(|i| i.preview.unwrap_or(0) <= offset)
                .saturating_sub(1)
        } else {
            0
        };
        Self {
            kind,
            query: String::new(),
            filtered: (0..items.len()).collect(),
            items,
            selected,
        }
    }
    pub fn reflow(&mut self, doc: &Document) {
        for (i, item) in self.items.iter_mut().enumerate() {
            if let Some(e) = match self.kind {
                Kind::Contents | Kind::Copy => doc.headings.get(i),
                Kind::Tasks => doc.tasks.get(i),
                _ => None,
            } {
                item.preview = Some(e.row);
                if self.kind == Kind::Contents {
                    item.action = Action::Jump(e.row)
                }
            }
        }
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn update(&mut self) {
        let q = self.query.to_lowercase();
        let number =
            self.kind != Kind::Commands && !q.is_empty() && q.bytes().all(|c| c.is_ascii_digit());
        self.filtered = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                if number {
                    item.key.starts_with(&q)
                } else {
                    let search = item.name.to_lowercase();
                    item.key == self.query || q.split_whitespace().all(|s| search.contains(s))
                }
            })
            .map(|(i, _)| i)
            .collect();
        self.selected = self
            .filtered
            .iter()
            .position(|&i| self.items[i].key == self.query)
            .unwrap_or(0)
    }
    pub fn step(&mut self, n: isize) {
        if !self.filtered.is_empty() {
            self.selected =
                (self.selected as isize + n).rem_euclid(self.filtered.len() as isize) as usize
        }
    }
    pub fn preview(&self) -> Option<usize> {
        self.filtered
            .get(self.selected)
            .and_then(|i| self.items[*i].preview)
    }
    pub fn action(&self) -> Option<Action> {
        self.filtered
            .get(self.selected)
            .map(|i| self.items[*i].action.clone())
    }
    pub fn panel(&self, w: usize, h: usize, ink: Ink) -> Vec<String> {
        let commands = self.kind == Kind::Commands;
        let spacious = commands && h >= 16;
        let available = if commands {
            h.saturating_sub(if spacious { 5 } else { 2 })
        } else {
            (h / 3).clamp(2, 9).min(h.saturating_sub(3))
        };
        let count = self.filtered.len().clamp(1, available.max(1));
        let first = self
            .selected
            .saturating_sub(count / 2)
            .min(self.filtered.len().saturating_sub(count));
        let status = if self.query.is_empty() {
            "Type to filter".to_string()
        } else {
            self.query.clone()
        };
        let title = self.kind.title();
        let mut out = Vec::new();
        if spacious {
            out.push(String::new())
        } else if !commands && h >= 4 {
            out.push(paint(ink.faint, &"─".repeat(w)))
        }
        out.push(format!(
            "{}\x1b[0m{}",
            format_args!("\x1b[1m{}{}", ink.title, ellipsis(title, w)),
            if w > title.len() + 4 {
                paint(
                    ink.dim,
                    &format!("   {}", ellipsis(&status, w - title.len() - 3)),
                )
            } else {
                String::new()
            }
        ));
        if spacious {
            out.push(String::new())
        }
        let k = self
            .items
            .iter()
            .map(|s| s.key.len())
            .max()
            .unwrap_or_default()
            .min(10);
        if self.filtered.is_empty() {
            out.push(paint(ink.dim, "No match".get(..w.min(8)).unwrap_or("")))
        }
        for (j, i) in self.filtered.iter().enumerate().skip(first).take(count) {
            let item = &self.items[*i];
            let line = ellipsis(&format!(" {:>k$}   {}", item.key, item.name), w);
            let text = if self.selected == j {
                format!(
                    "{}{}{}{}{}",
                    ink.select,
                    ink.strong,
                    line,
                    " ".repeat(w - width(&line)),
                    RESET
                )
            } else if k + 4 < w {
                format!(
                    "{} {:>k$}   {}{}{RESET}",
                    ink.link,
                    item.key,
                    ink.body,
                    ellipsis(&item.name, w - k - 4)
                )
            } else {
                paint(ink.body, &line)
            };
            out.push(text)
        }
        if commands {
            out.resize(h.saturating_sub(1), String::new())
        }
        out.push(paint(
            ink.dim,
            &ellipsis("↑ ↓ move    Enter select    Esc close", w),
        ));
        out.truncate(h);
        out
    }
}
