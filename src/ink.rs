//! Cell-aware text runs. Source text is never interpreted as terminal output.
mod palette;
use std::{borrow::Cow, ops::Range, sync::Arc};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub const RESET: &str = "\x1b[0m";
pub type Color = &'static str;

#[derive(Clone, Copy, Debug)]
pub struct Ink {
    pub body: Color,
    pub strong: Color,
    pub dim: Color,
    pub faint: Color,
    pub title: Color,
    pub accent: Color,
    pub warm: Color,
    pub link: Color,
    pub select: Color,
    pub search: Color,
    pub code: &'static CodeInk,
}
#[derive(Debug)]
pub struct CodeInk {
    pub bg: Color,
    pub variable: Color,
    pub key: Color,
    pub add: Color,
    pub add_bg: Color,
    pub remove: Color,
    pub remove_bg: Color,
}
impl Ink {
    // Text sits on the terminal's own background.
    pub fn new(dark: bool) -> Self {
        if let Some(ink) = palette::custom(dark) {
            return ink;
        }
        if dark {
            // Dark
            Self {
                body: "\x1b[38;2;224;222;244m",
                strong: "\x1b[38;2;248;243;235m",
                dim: "\x1b[38;2;166;163;191m",
                faint: "\x1b[38;2;82;79;103m",
                title: "\x1b[38;2;201;171;233m",
                accent: "\x1b[38;2;235;188;186m",
                warm: "\x1b[38;2;246;193;119m",
                link: "\x1b[38;2;155;212;208m",
                select: "\x1b[48;2;74;68;102m",
                search: "\x1b[48;2;43;67;82m",
                code: &CodeInk {
                    bg: "\x1b[48;2;37;35;54m",
                    variable: "\x1b[38;2;226;223;240m",
                    key: "\x1b[38;2;156;207;216m",
                    add: "\x1b[38;2;168;201;143m",
                    add_bg: "\x1b[48;2;42;44;49m",
                    remove: "\x1b[38;2;240;127;158m",
                    remove_bg: "\x1b[48;2;51;35;51m",
                },
            }
        } else {
            // Light
            Self {
                body: "\x1b[38;2;87;82;121m",
                strong: "\x1b[38;2;52;47;73m",
                dim: "\x1b[38;2;109;101;129m",
                faint: "\x1b[38;2;211;201;196m",
                title: "\x1b[38;2;105;74;148m",
                accent: "\x1b[38;2;149;62;99m",
                warm: "\x1b[38;2;149;77;25m",
                link: "\x1b[38;2;29;104;107m",
                select: "\x1b[48;2;227;220;238m",
                search: "\x1b[48;2;210;225;233m",
                code: &CodeInk {
                    bg: "\x1b[48;2;239;233;230m",
                    variable: "\x1b[38;2;78;73;103m",
                    key: "\x1b[38;2;31;90;115m",
                    add: "\x1b[38;2;63;112;73m",
                    add_bg: "\x1b[48;2;237;235;226m",
                    remove: "\x1b[38;2;154;69;105m",
                    remove_bg: "\x1b[48;2;243;232;228m",
                },
            }
        }
    }
}

pub fn clean(s: &str) -> Cow<'_, str> {
    if !s.chars().any(|c| c.is_control() || c == '\u{10eeee}') {
        return Cow::Borrowed(s);
    }
    Cow::Owned(
        s.chars()
            .map(|c| {
                if c.is_control() || c == '\u{10eeee}' {
                    ' '
                } else {
                    c
                }
            })
            .collect(),
    )
}
pub fn width(s: &str) -> usize {
    if s.is_ascii() { s.len() } else { s.width() }
}
pub fn cut(s: &str, limit: usize) -> &str {
    if s.as_bytes()[..s.len().min(limit.saturating_add(1))].is_ascii() {
        return &s[..s.len().min(limit)];
    }
    let mut used = 0;
    for (i, c) in s.grapheme_indices(true) {
        used += width(c);
        if used > limit {
            return &s[..i];
        }
    }
    s
}
pub fn ellipsis(s: &str, limit: usize) -> String {
    if limit == 0 {
        return String::new();
    }
    if width(s) <= limit {
        return s.to_owned();
    }
    format!("{}…", cut(s, limit - 1).trim_end())
}
pub fn paint(color: Color, s: &str) -> String {
    if s.is_empty() {
        String::new()
    } else {
        format!("{color}{s}{RESET}")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub fg: Color,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub href: Option<Arc<str>>,
}
impl Style {
    pub fn fg(fg: Color) -> Self {
        Self {
            fg,
            ..Default::default()
        }
    }
    pub fn bold(fg: Color) -> Self {
        Self {
            fg,
            bold: true,
            ..Default::default()
        }
    }
    pub fn span(&self, out: &mut String, s: &str) {
        if s.is_empty() {
            return;
        }
        out.push_str(self.fg);
        if self.bold {
            out.push_str("\x1b[1m")
        }
        if self.italic {
            out.push_str("\x1b[3m")
        }
        if self.strike {
            out.push_str("\x1b[9m")
        }
        if let Some(href) = &self.href {
            out.push_str("\x1b]8;;");
            out.push_str(href);
            out.push_str("\x1b\\\x1b[4m");
        }
        out.push_str(s);
        if self.href.is_some() {
            out.push_str("\x1b]8;;\x1b\\")
        }
        out.push_str(RESET)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Rich {
    pub text: String,
    runs: Vec<(usize, Style)>,
}
#[derive(Clone, Debug, Default)]
pub struct Line {
    pub text: String,
    pub ansi: String,
    /// Separator to reconstruct prose across a soft wrap. None means a hard break.
    pub join: Option<&'static str>,
}
impl Line {
    pub fn new(s: &str, fg: Color) -> Self {
        Self {
            text: s.into(),
            ansi: paint(fg, s),
            join: None,
        }
    }
    pub fn spaces(&mut self, n: usize) {
        self.push(&" ".repeat(n))
    }
    pub fn push(&mut self, s: &str) {
        self.text.push_str(s);
        self.ansi.push_str(s)
    }
    pub fn append(&mut self, other: &Self) {
        self.text.push_str(&other.text);
        self.ansi.push_str(&other.ansi)
    }
    pub fn prefix(&mut self, pre: &Self) {
        self.text.insert_str(0, &pre.text);
        self.ansi.insert_str(0, &pre.ansi)
    }
}
impl Rich {
    pub fn push(&mut self, text: &str, style: &Style) {
        if text.is_empty() {
            return;
        }
        if self.runs.last().is_none_or(|(_, s)| s != style) {
            self.runs.push((self.text.len(), style.clone()));
        }
        self.text.push_str(text);
    }
    pub fn slice(&self, r: Range<usize>) -> Line {
        let mut ansi = String::new();
        let start = self
            .runs
            .partition_point(|(s, _)| *s <= r.start)
            .saturating_sub(1);
        for i in start..self.runs.len() {
            let (s, style) = &self.runs[i];
            if *s >= r.end {
                break;
            }
            let e = self.runs.get(i + 1).map_or(r.end, |(n, _)| (*n).min(r.end));
            style.span(&mut ansi, &self.text[r.start.max(*s)..e]);
        }
        Line {
            text: self.text[r].into(),
            ansi,
            join: None,
        }
    }
    pub fn wrap(&self, w: usize, code: bool) -> Vec<Line> {
        let mut lines = Vec::new();
        let mut base = 0;
        for paragraph in self.text.split('\n') {
            let right = if code {
                paragraph
            } else {
                paragraph.trim_end()
            };
            let mut s = if code { right } else { right.trim_start() };
            if s.is_empty() {
                lines.push(Line::default())
            }
            let mut join = None;
            while !s.is_empty() {
                let mut part = cut(s, w.max(1));
                if part.is_empty() {
                    // A terminal can't draw a double-width glyph in one column.
                    let mut line = Line::new("�", "");
                    line.join = join;
                    lines.push(line);
                    join = Some("");
                    s = &s[s.graphemes(true).next().unwrap().len()..];
                    continue;
                }
                if part.len() < s.len() && !code {
                    let rest = &s[part.len()..];
                    if !rest.starts_with(char::is_whitespace) {
                        if let Some(i) = part.rfind(char::is_whitespace).filter(|i| *i > 0) {
                            part = part[..i].trim_end();
                        } else if rest.starts_with([',', '.', ';', ':', ')', '!', '?'])
                            && part.len() > 2
                        {
                            let split = part.grapheme_indices(true).next_back().unwrap().0;
                            if split > 0 {
                                part = &part[..split]
                            }
                        }
                    }
                    // Balance the final pair when a short word would be left alone.
                    let tail = s[part.len()..].trim_start();
                    if w >= 24
                        && tail.len() < 9
                        && !tail.contains(' ')
                        && let Some(i) = part.rfind(' ')
                        && i > w / 2
                        && width(&s[i + 1..]) <= w
                    {
                        part = part[..i].trim_end();
                    }
                }
                let pos = base + right.len() - s.len();
                let mut line = self.slice(pos..pos + part.len());
                line.join = join;
                lines.push(line);
                let rest = &s[part.len()..];
                s = if code { rest } else { rest.trim_start() };
                join = Some(if s.len() == rest.len() { "" } else { " " });
            }
            base += paragraph.len() + 1;
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wrap_never_tears_clusters_or_loses_text() {
        let mut r = Rich::default();
        r.push("abc e\u{301}👨‍👨‍👧‍👧中文🇵🇱", &Style::bold("x"));
        for w in 2..12 {
            let lines = r.wrap(w, true);
            assert!(lines.iter().all(|l| width(&l.text) <= w));
            assert_eq!(
                lines.into_iter().map(|l| l.text).collect::<String>(),
                r.text
            );
        }
    }
    #[test]
    fn hyperlinks_are_closed_on_every_line() {
        let mut r = Rich::default();
        r.push(
            "one two three",
            &Style {
                href: Some("https://a".into()),
                ..Style::default()
            },
        );
        for l in r.wrap(5, false) {
            assert!(l.ansi.ends_with("\x1b]8;;\x1b\\\x1b[0m"))
        }
    }
}
