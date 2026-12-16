//! Parse the document as a unit (references and fences have non-local scope).
//! Reuse laid-out blocks by source, context and width. Source offsets are
//! relative inside cached pieces, so insertions above them require no reflow.
use crate::{ink::*, media::Media, syntax, table};
use pulldown_cmark::{CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};
use std::{
    borrow::Cow,
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Debug, Clone, Default)]
pub struct Row {
    pub line: usize,
    pub text: Arc<str>,
    pub ansi: Arc<str>,
    pub media: bool,
    pub join: Option<&'static str>,
}
impl Row {
    fn new(line: usize, l: Line) -> Self {
        Self {
            line,
            text: l.text.into(),
            ansi: l.ansi.into(),
            media: false,
            join: l.join,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Entry {
    pub line: usize,
    pub row: usize,
    pub name: String,
    pub level: usize,
    pub checked: bool,
}
#[derive(Default, Debug)]
pub struct Document {
    pub rows: Vec<Row>,
    pub headings: Vec<Entry>,
    pub tasks: Vec<Entry>,
    pub reused: usize,
}
impl Document {
    #[cfg(test)]
    pub fn plain(&self) -> String {
        let mut out = String::new();
        for row in &self.rows {
            out.push_str(&row.text);
            out.push('\n')
        }
        out
    }
    pub fn section(&self, offset: usize) -> Option<&Entry> {
        self.headings.get(
            self.headings
                .partition_point(|h| h.row <= offset)
                .checked_sub(1)?,
        )
    }
    fn extend(&mut self, piece: &Document, base: usize) {
        if piece.rows.is_empty() {
            return;
        }
        if !self.rows.is_empty() {
            self.rows.push(Row {
                line: base,
                ..Default::default()
            })
        }
        let shift = |e: &Entry| Entry {
            line: e.line + base,
            row: e.row + self.rows.len(),
            ..e.clone()
        };
        self.headings.extend(piece.headings.iter().map(shift));
        self.tasks.extend(piece.tasks.iter().map(shift));
        self.rows.extend(piece.rows.iter().map(|r| Row {
            line: r.line + base,
            ..r.clone()
        }));
    }
}
pub const OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_FOOTNOTES)
    .union(Options::ENABLE_GFM);

struct Cached {
    raw: Box<str>,
    piece: Document,
    epoch: u64,
}
pub struct Renderer {
    cache: HashMap<u64, Cached>,
    epoch: u64,
    dir: PathBuf,
    links: bool,
    emoji: bool,
}
type Token<'a> = (Event<'a>, Range<usize>);
fn line_at(starts: &[usize], offset: usize) -> usize {
    starts.partition_point(|n| *n <= offset).saturating_sub(1)
}
impl Renderer {
    pub fn new(path: &Path) -> Self {
        Self {
            cache: HashMap::new(),
            epoch: 0,
            dir: path.parent().unwrap_or(Path::new(".")).to_path_buf(),
            links: std::env::var("MDW_LINKS").as_deref() != Ok("0"),
            emoji: std::env::var("MDW_EMOJI").as_deref() != Ok("0"),
        }
    }
    pub fn render(&mut self, source: &str, w: usize, dark: bool, media: &Media) -> Document {
        self.epoch += 1;
        let w = w.max(1);
        let mut starts = vec![0];
        starts.extend(source.match_indices('\n').map(|(i, _)| i + 1));
        let parser = Parser::new_ext(source, OPTIONS).into_offset_iter();
        let mut tokens = Vec::new();
        let mut doc = Document::default();
        let mut depth = 0usize;
        let mut context = DefaultHasher::new();
        for (event, span) in parser {
            match &event {
                Event::Start(tag) => {
                    depth += 1;
                    if let Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } = tag {
                        dest_url.hash(&mut context);
                    }
                }
                Event::End(_) => depth = depth.saturating_sub(1),
                _ => {}
            }
            if tokens.is_empty() {
                std::mem::discriminant(&event).hash(&mut context)
            }
            tokens.push((event, span));
            if depth != 0 {
                continue;
            }
            let range = &tokens[0].1;
            let base = line_at(&starts, range.start);
            let raw = &source[range.clone()];
            raw.hash(&mut context);
            (w, dark, range.start - starts[base]).hash(&mut context);
            if media.has_images()
                && (raw.contains("![") || raw.contains('<') || raw.contains("mermaid"))
            {
                (base, media.revision()).hash(&mut context);
            }
            let key = std::mem::take(&mut context).finish();
            if let Some(hit) = self.cache.get_mut(&key).filter(|v| v.raw.as_ref() == raw) {
                hit.epoch = self.epoch;
                doc.extend(&hit.piece, base);
                doc.reused += 1;
            } else {
                let piece =
                    Builder::new(w, Ink::new(dark), self).build(&tokens, &starts, base, media);
                doc.extend(&piece, base);
                self.cache.insert(
                    key,
                    Cached {
                        raw: raw.into(),
                        piece,
                        epoch: self.epoch,
                    },
                );
            }
            tokens.clear();
        }
        let epoch = self.epoch;
        self.cache.retain(|_, v| v.epoch == epoch);
        if doc.rows.is_empty() {
            doc.rows.push(Row::default())
        }
        doc
    }
}

fn shortcodes(s: &str) -> Cow<'_, str> {
    if !s.contains(':') {
        return Cow::Borrowed(s);
    }
    let mut out = String::new();
    let mut from = 0;
    let mut last = None;
    for (end, _) in s.match_indices(':') {
        if let Some(i) = last
            && end > i + 1
            && end - i < 80
        {
            let code = &s[i + 1..end];
            let parsed = match code {
                "white_check_mark" | "heavy_check_mark" => Some("✅"),
                "warning" => Some("⚠️"),
                "x" => Some("❌"),
                "skin-tone-2" => Some("🏻"),
                "skin-tone-3" => Some("🏼"),
                "skin-tone-4" => Some("🏽"),
                "skin-tone-5" => Some("🏾"),
                "skin-tone-6" => Some("🏿"),
                "simple_smile" => Some("🙂"),
                _ => emojis::get_by_shortcode(code).map(|e| e.as_str()),
            };
            if let Some(emoji) = parsed {
                out.push_str(&s[from..i]);
                out.push_str(emoji);
                from = end + 1;
                last = None;
                continue;
            }
        }
        last = Some(end)
    }
    if from == 0 {
        return Cow::Borrowed(s);
    }
    out.push_str(&s[from..]);
    Cow::Owned(out)
}
pub(crate) fn href(url: &str, dir: &Path) -> Option<Arc<str>> {
    if url.is_empty() || url.len() > 8192 || url.chars().any(char::is_control) {
        return None;
    }
    let s = if ["https://", "http://", "mailto:", "file://"]
        .iter()
        .any(|p| url.starts_with(*p))
    {
        url.to_owned()
    } else if url.starts_with('#') || url.split('/').next().unwrap_or("").contains(':') {
        return None;
    } else {
        format!("file://{}", dir.join(url).display())
    };
    if s.chars().any(char::is_control) {
        return None;
    }
    Some(s.replace(' ', "%20").into())
}

struct Builder<'a> {
    options: &'a Renderer,
    w: usize,
    ink: Ink,
    doc: Document,
    buf: Rich,
    line: usize,
    style: Style,
    stack: Vec<Style>,
    lists: Vec<Option<u64>>,
    marker: String,
    indent: usize,
    quote: usize,
    head: usize,
    task: Option<bool>,
}
impl<'a> Builder<'a> {
    fn new(w: usize, ink: Ink, options: &'a Renderer) -> Self {
        Self {
            options,
            w,
            ink,
            doc: Document::default(),
            buf: Rich::default(),
            line: 0,
            style: Style::fg(ink.body),
            stack: Vec::new(),
            lists: vec![],
            marker: String::new(),
            indent: 0,
            quote: 0,
            head: 0,
            task: None,
        }
    }
    fn base(&self) -> Style {
        if self.quote > 0 {
            Style {
                italic: true,
                ..Style::fg(self.ink.dim)
            }
        } else {
            Style::fg(if self.task == Some(true) {
                self.ink.dim
            } else {
                self.ink.body
            })
        }
    }
    fn push(&mut self) {
        self.stack.push(self.style.clone())
    }
    fn pop(&mut self) {
        self.style = self.stack.pop().unwrap_or_else(|| self.base())
    }
    fn flush(&mut self) {
        if self.buf.text.is_empty() && self.task.is_none() {
            return;
        }
        let name = || {
            self.buf
                .text
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        };
        if self.head > 0 || self.task.is_some() {
            let e = Entry {
                line: self.line,
                row: self.doc.rows.len(),
                name: name(),
                level: self.head,
                checked: self.task.unwrap_or(false),
            };
            if self.head > 0 {
                self.doc.headings.push(e)
            } else {
                self.doc.tasks.push(e)
            }
        }
        let color = match self.task {
            Some(true) => self.ink.link,
            Some(false) => self.ink.accent,
            None => self.ink.dim,
        };
        let prefix = cut(&self.marker, self.w.saturating_sub(2));
        let size = width(prefix);
        let indent = self
            .indent
            .saturating_add(2 * self.quote)
            .min(self.w.saturating_sub(size + 2));
        let mut first = Line::default();
        first.spaces(indent);
        first.append(&Line::new(prefix, color));
        let mut next = Line::default();
        next.spaces(indent + size);
        for (i, mut l) in self
            .buf
            .wrap(self.w.saturating_sub(indent + size).max(1), false)
            .into_iter()
            .enumerate()
        {
            l.prefix(if i == 0 { &first } else { &next });
            self.doc.rows.push(Row::new(self.line, l));
        }
        self.buf = Rich::default();
        self.indent += size;
        self.marker.clear();
        self.task = None;
        self.style = self.base()
    }
    fn text(&mut self, s: &str) {
        let s = clean(s);
        let text = s;
        let prose = |s: &str, buf: &mut Rich| {
            if self.options.emoji {
                buf.push(&shortcodes(s), &self.style)
            } else {
                buf.push(s, &self.style)
            }
        };
        if text.contains("://") || text.contains('@') {
            for seg in linkify::LinkFinder::new().spans(&text) {
                if let Some(kind) = seg.kind() {
                    if !self.options.links || self.style.href.is_some() {
                        self.buf.push(seg.as_str(), &self.style);
                        continue;
                    }
                    let url = if *kind == linkify::LinkKind::Email {
                        format!("mailto:{}", seg.as_str())
                    } else {
                        seg.as_str().to_owned()
                    };
                    self.buf.push(
                        seg.as_str(),
                        &Style {
                            fg: self.ink.link,
                            href: href(&url, &self.options.dir),
                            ..self.style.clone()
                        },
                    )
                } else {
                    prose(seg.as_str(), &mut self.buf)
                }
            }
        } else {
            prose(&text, &mut self.buf)
        }
    }
    fn inline(&mut self, e: &Event<'_>) {
        match e {
            Event::Text(s) => self.text(s),
            Event::Code(s) | Event::InlineMath(s) | Event::DisplayMath(s) => self.buf.push(
                &clean(s),
                &Style {
                    fg: self.ink.warm,
                    ..self.style.clone()
                },
            ),
            Event::SoftBreak => self.buf.push(" ", &self.style),
            Event::HardBreak => self.buf.push("\n", &self.style),
            Event::InlineHtml(s) | Event::Html(s) => {
                let trim = s.trim();
                if matches!(trim, "<br>" | "<br/>" | "<br />") {
                    self.buf.push("\n", &self.style)
                } else if !trim.starts_with("<!--")
                    && !matches!(trim, "<kbd>" | "</kbd>" | "<u>" | "</u>")
                {
                    self.text(trim)
                }
            }
            Event::FootnoteReference(label) => self
                .buf
                .push(&format!("[{}]", clean(label)), &Style::fg(self.ink.link)),
            Event::Start(Tag::Strong) => {
                self.push();
                self.style.bold = true;
                if self.style.fg == self.ink.body {
                    self.style.fg = self.ink.strong
                }
            }
            Event::Start(Tag::Emphasis) => {
                self.push();
                self.style.italic = true
            }
            Event::Start(Tag::Strikethrough) => {
                self.push();
                self.style.strike = true;
                self.style.fg = self.ink.dim
            }
            Event::Start(Tag::Link {
                dest_url,
                link_type,
                ..
            }) => {
                self.push();
                self.style.fg = self.ink.link;
                if self.options.links {
                    let url = if *link_type == LinkType::Email {
                        format!("mailto:{dest_url}")
                    } else {
                        dest_url.to_string()
                    };
                    self.style.href = href(&url, &self.options.dir);
                }
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                self.push();
                self.style.fg = self.ink.dim;
                self.buf.push("Image · ", &self.style);
                if self.options.links {
                    self.style.href = href(dest_url, &self.options.dir)
                }
            }
            Event::End(
                TagEnd::Strong
                | TagEnd::Emphasis
                | TagEnd::Strikethrough
                | TagEnd::Link
                | TagEnd::Image,
            ) => self.pop(),
            _ => {}
        }
    }
    fn code(&mut self, s: &str, lang: &str, base: usize) {
        let gap = usize::from(self.w >= 8);
        let w = (self.w - gap * 2).max(1);
        for (i, source) in s.lines().enumerate() {
            let (rich, bg) = syntax::highlight(source, lang, self.ink);
            let leading = (rich.text.len() - rich.text.trim_start().len()).min(w / 3);
            let mut start = 0;
            loop {
                let left = if start > 0 { leading } else { 0 };
                let mut end = start + cut(&rich.text[start..], w - left).len();
                let mut line = if end == start && start < rich.text.len() {
                    use unicode_segmentation::UnicodeSegmentation;
                    end += rich.text[start..].graphemes(true).next().unwrap().len();
                    Line::new("�", self.ink.body)
                } else {
                    rich.slice(start..end)
                };
                line.prefix(&Line::new(&" ".repeat(gap + left), ""));
                line.spaces(self.w.saturating_sub(width(&line.text)));
                line.ansi = format!(
                    "{bg}{}{RESET}",
                    line.ansi.replace(RESET, &format!("{RESET}{bg}"))
                );
                self.doc.rows.push(Row::new(base + i, line));
                if end >= rich.text.len() {
                    break;
                }
                start = end;
            }
        }
    }

    fn build(
        mut self,
        tokens: &[Token<'_>],
        starts: &[usize],
        base: usize,
        media: &Media,
    ) -> Document {
        let mut i = 0;
        let mut rendered_until = 0;
        let mut records: Vec<table::Record> = vec![];
        let mut align = None;
        let mut header = false;
        let mut in_comment = false;
        while i < tokens.len() {
            let (event, span) = &tokens[i];
            i += 1;
            let source = line_at(starts, span.start);
            let line = source - base;
            if let Event::Html(t) = event
                && (in_comment || t.trim_start().starts_with("<!--"))
            {
                in_comment = !t.contains("-->");
                continue;
            }
            if source < rendered_until && !matches!(event, Event::End(_)) {
                continue;
            }
            if media.has_images()
                && source >= rendered_until
                && let Some(block) = media.block(source)
                && !matches!(
                    event,
                    Event::End(_) | Event::Start(Tag::List(_) | Tag::Item | Tag::BlockQuote(_))
                )
            {
                self.flush();
                for a in &block.rows {
                    let text = if a.contains('\u{10eeee}') {
                        String::new()
                    } else {
                        strip_sgr(a)
                    };
                    self.doc.rows.push(Row {
                        line,
                        text: text.into(),
                        ansi: a.as_str().into(),
                        media: true,
                        join: None,
                    });
                }
                rendered_until = source + block.consumed;
                self.marker.clear();
                continue;
            }
            if self.buf.text.is_empty() && self.task.is_none() && self.head == 0 {
                self.line = line
            }
            match event {
                Event::Start(Tag::Table(cols)) => {
                    self.flush();
                    align = Some(cols)
                }
                Event::Start(Tag::TableHead | Tag::TableRow) => {
                    records.push((line, vec![]));
                    header = matches!(event, Event::Start(Tag::TableHead))
                }
                Event::Start(Tag::TableCell) => {
                    self.style = if header {
                        Style::bold(self.ink.strong)
                    } else {
                        self.base()
                    }
                }
                Event::End(TagEnd::TableCell) => {
                    if let Some((_, row)) = records.last_mut() {
                        row.push(std::mem::take(&mut self.buf))
                    }
                }
                Event::End(TagEnd::Table) => {
                    if let Some(cols) = align.take() {
                        for (line, l) in table::layout(&records, cols, self.w, self.ink) {
                            self.doc.rows.push(Row::new(line, l))
                        }
                    }
                    records.clear();
                    self.style = self.base()
                }
                Event::Start(Tag::CodeBlock(kind)) => {
                    self.flush();
                    let mut code = String::new();
                    while let Some((ev, _)) = tokens.get(i) {
                        i += 1;
                        if let Event::Text(text) = ev {
                            code.push_str(text)
                        }
                        if matches!(ev, Event::End(TagEnd::CodeBlock)) {
                            break;
                        }
                    }
                    let (lang, shift) = match kind {
                        CodeBlockKind::Fenced(lang) => {
                            (lang.split_whitespace().next().unwrap_or(""), 1)
                        }
                        _ => ("", 0),
                    };
                    self.code(&code, lang, line + shift);
                }
                Event::Start(Tag::Heading { level, .. }) => {
                    self.flush();
                    self.head = *level as usize;
                    self.line = line;
                    self.style = match self.head {
                        1 => Style::bold(self.ink.title),
                        2 => Style::bold(self.ink.strong),
                        3 => Style::bold(self.ink.accent),
                        _ => Style {
                            italic: true,
                            ..Style::bold(self.ink.dim)
                        },
                    }
                }
                Event::End(TagEnd::Heading(_)) => {
                    self.flush();
                    self.head = 0;
                    self.style = self.base()
                }
                Event::Start(Tag::List(n)) => {
                    self.flush();
                    self.lists.push(*n)
                }
                Event::End(TagEnd::List(_)) => {
                    self.flush();
                    self.lists.pop();
                    self.indent = self.lists.len() * 2
                }
                Event::Start(Tag::Item) => {
                    self.flush();
                    self.indent = self.lists.len().saturating_sub(1) * 2;
                    let len = self.lists.len();
                    self.marker = match self.lists.last_mut() {
                        Some(Some(v)) => {
                            let s = format!("{v}. ");
                            *v = v.saturating_add(1);
                            s
                        }
                        _ => if len == 1 { "• " } else { "◦ " }.to_string(),
                    }
                }
                Event::TaskListMarker(done) => {
                    self.task = Some(*done);
                    self.style = self.base();
                    self.marker = if *done { "✓  " } else { "○  " }.into();
                    self.line = line
                }
                Event::End(TagEnd::Item) => {
                    self.flush();
                    self.marker.clear()
                }
                Event::Start(Tag::BlockQuote(kind)) => {
                    self.flush();
                    self.quote += 1;
                    self.style = self.base();
                    if let Some(k) = kind {
                        self.buf
                            .push(&format!("{k:?}  "), &Style::bold(self.ink.accent))
                    }
                }
                Event::End(TagEnd::BlockQuote(_)) => {
                    self.flush();
                    self.quote = self.quote.saturating_sub(1);
                    self.style = self.base()
                }
                Event::Start(Tag::FootnoteDefinition(label)) => {
                    self.marker = format!("[{}] ", clean(label))
                }
                Event::End(TagEnd::Paragraph | TagEnd::HtmlBlock | TagEnd::FootnoteDefinition) => {
                    self.flush()
                }
                Event::Rule => {
                    self.flush();
                    self.doc.rows.push(Row::new(
                        line,
                        Line::new(&"─".repeat(self.w.min(14)), self.ink.faint),
                    ))
                }
                Event::Text(first) if matches!(tokens.get(i), Some((Event::Text(_), _))) => {
                    let mut joined = first.to_string();
                    while let Some((Event::Text(s), _)) = tokens.get(i) {
                        joined.push_str(s);
                        i += 1
                    }
                    self.text(&joined)
                }
                _ => self.inline(event),
            }
        }
        self.flush();
        self.doc
    }
}
fn strip_sgr(s: &str) -> String {
    let mut result = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for k in chars.by_ref() {
                if k == 'm' {
                    break;
                }
            }
        } else {
            result.push(c)
        }
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    fn render(s: &str, w: usize) -> Document {
        Renderer::new(Path::new("/test")).render(s, w, true, &Media::default())
    }
    #[test]
    fn safety_and_styling() {
        let d = render(
            "# Hello \x1b]8;;foo\x07\n\n[this link](javascript:bad) [second](https://hello.world)\n\n:rocket: `:rocket:`",
            64,
        );
        assert!(d.plain().contains("🚀 :rocket:"));
        assert!(!d.plain().contains('\x1b'));
        assert!(d.rows[2].ansi.contains("https://hello.world"));
        assert!(!d.rows[2].ansi.contains("javascript:"));
    }
    #[test]
    fn cache_handles_moved_blocks_and_references() {
        let mut r = Renderer::new(Path::new("/test"));
        let src = "# Heading\n\n- [x] This\n- [ ] That\n\n[link][id]\n\n[id]: https://a.org";
        let a = r.render(src, 44, true, &Media::default());
        let b = r.render(
            &format!("Added\n\n{}", src.replace("a.org", "b.org")),
            44,
            true,
            &Media::default(),
        );
        assert_eq!(a.tasks[1].line, 3);
        assert_eq!(b.tasks[1].line, 5);
        assert_eq!(b.headings[0].row, 2);
        assert!(b.reused >= 2);
        assert!(b.rows.last().unwrap().ansi.contains("b.org"));
        assert!(b.tasks[0].checked);
    }
    #[test]
    fn whitespace_and_comments() {
        let d = render(
            "é <br> Hello <br> α&#32;\n\n<!-- note\n secret line\n -->",
            34,
        );
        assert_eq!(d.plain(), "é\nHello\nα\n");
    }
    #[test]
    fn link_entities_and_colons() {
        let d = render(
            "https://example.com/?x=1&amp;y=2 and https://test.dev/:warning:/a :thumbsup::skin-tone-4:",
            120,
        );
        assert!(d.rows[0].ansi.contains("8;;https://example.com/?x=1&y=2"));
        assert!(d.rows[0].ansi.contains("8;;https://test.dev/:warning:/a"));
        assert!(d.plain().contains("👍🏽"));
    }
    #[test]
    fn responsive_showcase() {
        let s = include_str!("../examples/showcase.md");
        for w in 2..130 {
            let d = render(s, w);
            assert_eq!(d.tasks.len(), 4);
            assert_eq!(d.headings.len(), 5);
            for row in &d.rows {
                assert!(width(&row.text) <= w, "{} / {w} {row:?}", width(&row.text))
            }
            if w >= 23 {
                assert!(d.plain().contains("+560 m"))
            }
        }
    }
}
