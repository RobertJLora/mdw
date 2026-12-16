//! Kitty graphics for MDW. Only non-PNG conversions, opt-in downloads, and
//! diagram rendering need the optional Python adapter embedded at build time.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Write as _};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;
use std::{env, fs};
use unicode_width::UnicodeWidthChar;

const PLACEHOLDER: char = '\u{10eeee}';
const MAX_BYTES: u64 = 100_000_000;
const MAX_PIXELS: u64 = 24_000_000;
const MAX_IMAGES: usize = 512;
const MAX_PLACEHOLDER_BYTES: usize = 32 * 1024 * 1024;
const MAX_ID: u32 = 0xff_ffff;

// Kitty's fixed row/column index table.
const INDICES: [u32; 297] = [
    0x305, 0x30d, 0x30e, 0x310, 0x312, 0x33d, 0x33e, 0x33f, 0x346, 0x34a, 0x34b, 0x34c, 0x350,
    0x351, 0x352, 0x357, 0x35b, 0x363, 0x364, 0x365, 0x366, 0x367, 0x368, 0x369, 0x36a, 0x36b,
    0x36c, 0x36d, 0x36e, 0x36f, 0x483, 0x484, 0x485, 0x486, 0x487, 0x592, 0x593, 0x594, 0x595,
    0x597, 0x598, 0x599, 0x59c, 0x59d, 0x59e, 0x59f, 0x5a0, 0x5a1, 0x5a8, 0x5a9, 0x5ab, 0x5ac,
    0x5af, 0x5c4, 0x610, 0x611, 0x612, 0x613, 0x614, 0x615, 0x616, 0x617, 0x657, 0x658, 0x659,
    0x65a, 0x65b, 0x65d, 0x65e, 0x6d6, 0x6d7, 0x6d8, 0x6d9, 0x6da, 0x6db, 0x6dc, 0x6df, 0x6e0,
    0x6e1, 0x6e2, 0x6e4, 0x6e7, 0x6e8, 0x6eb, 0x6ec, 0x730, 0x732, 0x733, 0x735, 0x736, 0x73a,
    0x73d, 0x73f, 0x740, 0x741, 0x743, 0x745, 0x747, 0x749, 0x74a, 0x7eb, 0x7ec, 0x7ed, 0x7ee,
    0x7ef, 0x7f0, 0x7f1, 0x7f3, 0x816, 0x817, 0x818, 0x819, 0x81b, 0x81c, 0x81d, 0x81e, 0x81f,
    0x820, 0x821, 0x822, 0x823, 0x825, 0x826, 0x827, 0x829, 0x82a, 0x82b, 0x82c, 0x82d, 0x951,
    0x953, 0x954, 0xf82, 0xf83, 0xf86, 0xf87, 0x135d, 0x135e, 0x135f, 0x17dd, 0x193a, 0x1a17,
    0x1a75, 0x1a76, 0x1a77, 0x1a78, 0x1a79, 0x1a7a, 0x1a7b, 0x1a7c, 0x1b6b, 0x1b6d, 0x1b6e, 0x1b6f,
    0x1b70, 0x1b71, 0x1b72, 0x1b73, 0x1cd0, 0x1cd1, 0x1cd2, 0x1cda, 0x1cdb, 0x1ce0, 0x1dc0, 0x1dc1,
    0x1dc3, 0x1dc4, 0x1dc5, 0x1dc6, 0x1dc7, 0x1dc8, 0x1dc9, 0x1dcb, 0x1dcc, 0x1dd1, 0x1dd2, 0x1dd3,
    0x1dd4, 0x1dd5, 0x1dd6, 0x1dd7, 0x1dd8, 0x1dd9, 0x1dda, 0x1ddb, 0x1ddc, 0x1ddd, 0x1dde, 0x1ddf,
    0x1de0, 0x1de1, 0x1de2, 0x1de3, 0x1de4, 0x1de5, 0x1de6, 0x1dfe, 0x20d0, 0x20d1, 0x20d4, 0x20d5,
    0x20d6, 0x20d7, 0x20db, 0x20dc, 0x20e1, 0x20e7, 0x20e9, 0x20f0, 0x2cef, 0x2cf0, 0x2cf1, 0x2de0,
    0x2de1, 0x2de2, 0x2de3, 0x2de4, 0x2de5, 0x2de6, 0x2de7, 0x2de8, 0x2de9, 0x2dea, 0x2deb, 0x2dec,
    0x2ded, 0x2dee, 0x2def, 0x2df0, 0x2df1, 0x2df2, 0x2df3, 0x2df4, 0x2df5, 0x2df6, 0x2df7, 0x2df8,
    0x2df9, 0x2dfa, 0x2dfb, 0x2dfc, 0x2dfd, 0x2dfe, 0x2dff, 0xa66f, 0xa67c, 0xa67d, 0xa6f0, 0xa6f1,
    0xa8e0, 0xa8e1, 0xa8e2, 0xa8e3, 0xa8e4, 0xa8e5, 0xa8e6, 0xa8e7, 0xa8e8, 0xa8e9, 0xa8ea, 0xa8eb,
    0xa8ec, 0xa8ed, 0xa8ee, 0xa8ef, 0xa8f0, 0xa8f1, 0xaab0, 0xaab2, 0xaab3, 0xaab7, 0xaab8, 0xaabe,
    0xaabf, 0xaac1, 0xfe20, 0xfe21, 0xfe22, 0xfe23, 0xfe24, 0xfe25, 0xfe26, 0x10a0f, 0x10a38,
    0x1d185, 0x1d186, 0x1d187, 0x1d188, 0x1d189, 0x1d1aa, 0x1d1ab, 0x1d1ac, 0x1d1ad, 0x1d242,
    0x1d243, 0x1d244,
];

#[derive(Clone, Debug, Default)]
pub struct Block {
    pub consumed: usize,
    pub rows: Vec<String>,
    ids: Vec<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct Media {
    blocks: BTreeMap<usize, Block>,
    images: Vec<Image>,
    revision: u64,
}

#[derive(Clone, Debug, Hash)]
struct Image {
    id: u32,
    fingerprint: u64,
    bytes: u64,
    png: PathBuf,
    size: (usize, usize),
    grid: (usize, usize),
    alt: String,
}

struct Candidate {
    line: usize,
    consumed: usize,
    indent: usize,
    items: Vec<(String, String)>,
}

// Parse just the image-only lines. CommonMark handles links around images,
// escaped alt text, brackets, and balanced parentheses in paths.
fn image_line(body: &str) -> Option<Vec<(String, String)>> {
    if body.starts_with('<') {
        return html_image(body).map(|item| vec![item]);
    }
    let mut images = Vec::new();
    let mut in_image = false;
    for event in Parser::new(body) {
        match event {
            Event::Start(Tag::Image { dest_url, .. }) if !in_image => {
                images.push((String::new(), dest_url.to_string()));
                in_image = true;
            }
            Event::End(TagEnd::Image) => in_image = false,
            Event::Start(Tag::Link { .. } | Tag::Paragraph)
            | Event::End(TagEnd::Link | TagEnd::Paragraph) => {}
            Event::Text(text) | Event::Code(text) if in_image => {
                images.last_mut()?.0.push_str(&text)
            }
            Event::Text(text) if text.trim().is_empty() => {}
            _ if in_image => {}
            _ => {
                // Reports often use an unquoted local path with spaces.
                let (alt, path) = body
                    .strip_prefix("![")?
                    .strip_suffix(')')?
                    .split_once("](")?;
                let path = path.trim();
                if path.contains(' ') && !path.contains(['(', ')', '"', '\'']) && !alt.contains(']')
                {
                    return Some(vec![(alt.to_string(), path.to_string())]);
                }
                return None;
            }
        }
    }
    (!images.is_empty()).then_some(images)
}

fn html_image(body: &str) -> Option<(String, String)> {
    let lower = body.to_ascii_lowercase();
    let (mut link, mut alt) = (None, "");
    let mut pos = 0;
    while pos < body.len() {
        let start = pos + body[pos..].find('<')?;
        if !body[pos..start].trim().is_empty() {
            return None;
        }
        let end = start + lower[start..].find('>')?;
        let tag = lower[start + 1..end].trim_end_matches('/');
        let name = tag.split_whitespace().next()?;
        if name == "img" && tag.starts_with(name) && link.is_none() {
            let mut attrs = body[start + 1 + name.len()..start + 1 + tag.len()].trim();
            while !attrs.is_empty() {
                let key = attrs.split(['=', ' ', '\t']).next()?;
                attrs = attrs[key.len()..].trim_start();
                if !attrs.starts_with('=') {
                    continue;
                }
                attrs = attrs[1..].trim_start();
                let quote = attrs.chars().next()?;
                let value;
                if matches!(quote, '\'' | '"') {
                    (value, attrs) = attrs[1..].split_once(quote)?;
                } else {
                    let len = attrs.find(char::is_whitespace).unwrap_or(attrs.len());
                    (value, attrs) = attrs.split_at(len);
                }
                attrs = attrs.trim_start();
                if key.eq_ignore_ascii_case("src") {
                    link = Some(value);
                }
                if key.eq_ignore_ascii_case("alt") {
                    alt = value;
                }
            }
        } else if !matches!(name.trim_start_matches('/'), "a" | "p" | "div" | "center") {
            return None;
        }
        pos = end + 1;
    }
    Some((alt.to_owned(), link?.to_owned()))
}

fn candidates(source: &str) -> Vec<Candidate> {
    let mut result = Vec::new();
    let mut lines = source.split('\n').enumerate();
    let mut byte_offset = 0;
    // Use the parser's code ranges rather than guessing whether four spaces
    // are a code block or indentation underneath a list item.
    let mut code = Parser::new(source)
        .into_offset_iter()
        .filter_map(|(event, range)| {
            if let Event::Start(Tag::CodeBlock(kind)) = event {
                Some((kind, range))
            } else {
                None
            }
        })
        .peekable();
    let mut count = 0;
    while let Some((line, raw)) = lines.next() {
        let start = byte_offset;
        byte_offset += raw.len() + 1;
        if count >= MAX_IMAGES {
            break;
        }
        let body = raw.trim();
        if let Some((_, range)) = code.peek()
            && range.start < byte_offset
        {
            let (kind, range) = code.next().unwrap();
            let mut consumed = 1;
            while byte_offset < range.end {
                let Some((_, next)) = lines.next() else { break };
                consumed += 1;
                byte_offset += next.len() + 1;
            }
            if matches!(kind, CodeBlockKind::Fenced(ref info) if info.trim() == "mermaid")
                && let Some(delimiter) = body.chars().next().filter(|c| matches!(c, '`' | '~'))
                && let Some((diagram, closing)) = source[start..range.end]
                    .trim_end()
                    .split_once('\n')
                    .and_then(|(_, data)| data.rsplit_once('\n'))
                && closing.trim().len() >= body.chars().take_while(|&ch| ch == delimiter).count()
                && closing.trim().chars().all(|c| c == delimiter)
            {
                let kind = diagram
                    .lines()
                    .map(str::trim_start)
                    .find(|line| !line.is_empty() && !line.starts_with('%'))
                    .and_then(|line| line.split_whitespace().next())
                    .unwrap_or("diagram");
                result.push(Candidate {
                    line,
                    consumed,
                    indent: 0,
                    items: vec![(format!("Mermaid {kind}"), diagram.into())],
                });
                count += 1;
            }
            continue;
        }
        if (body.starts_with("![") || body.starts_with("[![") || body.starts_with('<'))
            && let Some(items) = image_line(body)
            && count + items.len() <= MAX_IMAGES
        {
            count += items.len();
            let indent = raw.len() - raw.trim_start().len();
            result.push(Candidate {
                line,
                consumed: 1,
                indent,
                items,
            });
        }
    }
    result
}

fn absolute(dest: &str, base: &Path) -> Option<PathBuf> {
    let path = dest.strip_prefix("file://").unwrap_or(dest);
    if path.split('/').next()?.contains(':') || path.starts_with("//") {
        return None;
    }
    let mut bytes = Vec::with_capacity(path.len());
    let mut it = path.bytes().peekable();
    while let Some(b) = it.next() {
        if b == b'%' {
            let mut check = it.clone();
            let high = check.next().and_then(|x| (x as char).to_digit(16));
            let low = check.next().and_then(|x| (x as char).to_digit(16));
            if let (Some(a), Some(b)) = (high, low) {
                bytes.push((a * 16 + b) as u8);
                it = check;
                continue;
            }
        }
        bytes.push(b);
    }
    let path = String::from_utf8(bytes).ok()?;
    let expanded = if let Some(rest) = path.strip_prefix("~/") {
        PathBuf::from(env::var_os("HOME")?).join(rest)
    } else {
        base.join(path)
    };
    std::path::absolute(expanded).ok()
}

fn fingerprint(value: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

#[derive(Clone, Debug)]
struct Png {
    path: PathBuf,
    size: (usize, usize),
    fingerprint: u64,
    bytes: u64,
}

fn png(path: &Path, max_pixels: u64) -> Option<Png> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let mut header = [0u8; 24];
    File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?
        .read_exact(&mut header)
        .ok()?;
    if header[..16] != *b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" {
        return None;
    }
    let w = u32::from_be_bytes(header[16..20].try_into().ok()?) as usize;
    let h = u32::from_be_bytes(header[20..24].try_into().ok()?) as usize;
    if w == 0 || h == 0 || w as u64 * h as u64 > max_pixels {
        return None;
    }
    Some(Png {
        path: path.into(),
        size: (w, h),
        bytes: meta.len(),
        fingerprint: fingerprint((path, meta.len(), meta.modified().ok()?)),
    })
}

type Key = (bool, String);

fn resolve(blocks: &[Candidate], base: &Path, dark: bool) -> HashMap<Key, Png> {
    let max_pixels = (budget() / 4).min(MAX_PIXELS);
    let mut resolved = HashMap::new();
    let mut pending = Vec::new();
    let mut jobs = Vec::new();
    let mut seen = HashSet::new();
    for block in blocks {
        for (_, dest) in &block.items {
            let key = (block.consumed > 1, dest.clone());
            if !seen.insert(key.clone()) {
                continue;
            }
            let job = if key.0 {
                json!(["diagram", dest])
            } else if let Some(path) = absolute(dest, base) {
                if let Some(image) = png(&path, max_pixels) {
                    resolved.insert(key, image);
                    continue;
                }
                if !fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES) {
                    continue;
                }
                let Some(path) = path.to_str() else {
                    continue;
                };
                json!(["convert", path])
            } else if env::var("MDW_IMG_REMOTE").as_deref() == Ok("1")
                && dest.split_once("://").is_some_and(|(s, _)| {
                    matches!(s.to_ascii_lowercase().as_str(), "http" | "https")
                })
            {
                json!(["url", dest])
            } else {
                continue;
            };
            pending.push(key);
            jobs.push(job);
        }
    }
    if !jobs.is_empty()
        && let Some(paths) = convert(json!({"jobs": jobs, "dark": dark, "pixels": max_pixels}))
    {
        for (key, value) in pending.into_iter().zip(paths) {
            if let Some(path) = value.as_str()
                && let Some(image) = png(Path::new(path), max_pixels)
            {
                resolved.insert(key, image);
            }
        }
    }
    resolved
}

fn convert(request: Value) -> Option<Vec<Value>> {
    let mut child = Command::new("python3")
        .args(["-I", "-c", include_str!("../lib/mdw/media.py")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let sent = child
        .stdin
        .take()?
        .write_all(request.to_string().as_bytes());
    let result = child.wait_with_output().ok()?;
    sent.ok()?;
    serde_json::from_slice(&result.stdout).ok()
}

fn budget() -> u64 {
    100_000_000
}

fn positive(name: &str, default: f64) -> f64 {
    env::var(name)
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(default)
}

fn cell_pixels() -> (usize, usize) {
    if let Ok(spec) = env::var("MDW_CELL_PX")
        && let Some((x, y)) = spec.split_once(['x', 'X'])
        && let (Ok(x), Ok(y)) = (x.trim().parse::<u16>(), y.trim().parse::<u16>())
        && x > 0
        && y > 0
    {
        return (x as usize, y as usize);
    }
    // SAFETY: TIOCGWINSZ writes one winsize into the supplied buffer.
    let mut size = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    if unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut size) } == 0
        && size.ws_col > 0
        && size.ws_row > 0
        && size.ws_xpixel >= size.ws_col
        && size.ws_ypixel >= size.ws_row
    {
        return (
            (size.ws_xpixel / size.ws_col) as usize,
            (size.ws_ypixel / size.ws_row) as usize,
        );
    }
    (9, 19)
}

fn grid(
    (w, h): (usize, usize),
    (cw, ch): (usize, usize),
    cols: usize,
    rows: usize,
) -> (usize, usize) {
    let (w, h, cw, ch) = (w as f64, h as f64, cw as f64, ch as f64);
    let density = if cw >= 14.0 { 1.0 } else { 0.5 };
    let max_rows =
        (positive("MDW_IMG_MAX_ROWS", INDICES.len() as f64) as usize).clamp(1, INDICES.len());
    let max_cols = cols.clamp(1, INDICES.len());
    let mut scale = (max_cols as f64 * cw / w).min(4. * density);
    if rows > 0 {
        let fit = rows.saturating_sub(3).max(1) as f64 * ch / h;
        scale = scale.min(fit.max(density));
    }
    scale = scale.min(max_rows as f64 * ch / h);
    (
        ((w * scale / cw).round() as usize).clamp(1, max_cols),
        ((h * scale / ch).round() as usize).clamp(1, max_rows),
    )
}

fn clip(text: &str, mut width: usize) -> String {
    text.chars()
        .take(2048)
        .filter(|ch| !ch.is_control() && *ch != PLACEHOLDER)
        .take_while(|ch| {
            let n = ch.width().unwrap_or(0);
            if n > width {
                return false;
            }
            width -= n;
            true
        })
        .collect()
}

fn append_rows(
    block: &mut Block,
    id: u32,
    grid: (usize, usize),
    indent: usize,
    width: usize,
    alt: &str,
) {
    let indices = INDICES.map(|cp| char::from_u32(cp).unwrap());
    let pad = " ".repeat(indent);
    let prefix = format!(
        "{pad}\x1b[38;2;{};{};{}m",
        id >> 16,
        (id >> 8) & 255,
        id & 255
    );
    for &y in &indices[..grid.1] {
        let mut row = String::with_capacity(prefix.len() + grid.0 * 10 + 4);
        row.push_str(&prefix);
        for &x in &indices[..grid.0] {
            row.extend([PLACEHOLDER, y, x]);
        }
        row.push_str("\x1b[0m");
        block.rows.push(row);
    }
    block.ids.push(id);
    if !alt.is_empty() {
        let label = clip(&format!("Image: {alt}"), width);
        block.rows.push(format!("{pad}\x1b[2m{label}\x1b[0m"));
    }
}

impl Media {
    pub fn should_prepare(source: &str, enabled: bool) -> bool {
        enabled
            && (source.contains("![")
                || source.contains("mermaid")
                || (source.contains('<')
                    && source.lines().any(|line| {
                        let body = line.trim_start();
                        body.starts_with('<')
                            && body
                                .as_bytes()
                                .windows(4)
                                .any(|s| s.eq_ignore_ascii_case(b"<img"))
                    })))
    }

    pub fn prepare(
        source: &str,
        path: &Path,
        cols: usize,
        rows: usize,
        enabled: bool,
        dark: bool,
    ) -> Self {
        let mut media = Self::default();
        if !Self::should_prepare(source, enabled) {
            return media;
        }
        let items = candidates(source);
        let files = resolve(&items, path.parent().unwrap_or(Path::new(".")), dark);
        if files.is_empty() {
            return media;
        }
        let mut ids = HashMap::new();
        let mut taken = HashSet::new();
        let mut remaining = MAX_PLACEHOLDER_BYTES;
        let cell = cell_pixels();
        let mut revision = DefaultHasher::new();
        for candidate in items {
            let indent = candidate.indent.min(cols.saturating_sub(8)).min(256);
            let width = cols.saturating_sub(indent).max(1);
            let Some(ready) = candidate
                .items
                .iter()
                .map(|(alt, dest)| {
                    let image = files.get(&(candidate.consumed > 1, dest.clone()))?;
                    Some((
                        image,
                        grid(image.size, cell, width, rows),
                        clip(alt.trim(), 512),
                    ))
                })
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let bytes: usize = ready
                .iter()
                .map(|(_, (c, r), _)| r * (c * 12 + indent + 30))
                .sum();
            if bytes > remaining {
                continue;
            }
            remaining -= bytes;
            let mut block = Block {
                consumed: candidate.consumed,
                ..Block::default()
            };
            for (file, grid, alt) in ready {
                let id = *ids.entry((file.fingerprint, grid)).or_insert_with(|| {
                    let mut id = (file.fingerprint as u32 & MAX_ID).max(1);
                    while !taken.insert(id) {
                        id = id % MAX_ID + 1;
                    }
                    media.images.push(Image {
                        id,
                        fingerprint: file.fingerprint,
                        bytes: file.bytes,
                        png: file.path.clone(),
                        size: file.size,
                        grid,
                        alt: alt.clone(),
                    });
                    id
                });
                (
                    candidate.line,
                    candidate.consumed,
                    file.fingerprint,
                    id,
                    grid,
                    indent,
                    width,
                    &alt,
                )
                    .hash(&mut revision);
                append_rows(&mut block, id, grid, indent, width, &alt);
            }
            media.blocks.insert(candidate.line, block);
        }
        media.revision = revision.finish();
        media
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn has_images(&self) -> bool {
        !self.images.is_empty()
    }
    pub fn block(&self, line: usize) -> Option<&Block> {
        self.blocks.get(&line)
    }

    pub fn preview_row(&self, ansi: &str) -> bool {
        let Some((before, _)) = ansi.split_once(PLACEHOLDER) else {
            return false;
        };
        let Some((_, rgb)) = before.rsplit_once("\x1b[38;2;") else {
            return false;
        };
        self.images.iter().any(|image| {
            let id = image.id;
            rgb == format!("{};{};{}m", id >> 16, (id >> 8) & 255, id & 255) && image.preview()
        })
    }

    pub fn zoom(&self, line: usize) -> Option<Zoom> {
        let (_, block) = self.blocks.iter().min_by_key(|(n, _)| n.abs_diff(line))?;
        let index = self.images.iter().position(|im| im.id == block.ids[0])?;
        Some(Zoom {
            index,
            ..Zoom::default()
        })
    }

    pub fn sync(&self, terminal: &mut TerminalImages, visible_lines: &[usize], out: &mut String) {
        if self.images.is_empty() {
            terminal.clear(out);
            return;
        }
        let mut visible = HashSet::new();
        for line in visible_lines {
            if let Some(block) = self.blocks.get(line) {
                visible.extend(block.ids.iter().copied());
            }
        }
        // Keep nearby images warm without pushing visible ones out of Rex's
        // per-pane memory and placement limits.
        let limit = budget();
        // Account for encoded size too. A tiny bitmap can have a large
        // metadata payload, all of which would be copied on inline transfer.
        let cost = |im: &Image| {
            (4 * im.size.0 as u64 * im.size.1 as u64)
                .max(im.bytes)
                .max(limit / 26)
        };
        let total: u64 = self.images.iter().map(cost).sum();
        let mut wanted = HashSet::new();
        let mut remaining = limit;
        if total <= limit {
            wanted.extend(self.images.iter().map(|im| im.id));
        } else {
            for im in &self.images {
                if visible.contains(&im.id) && cost(im) <= remaining {
                    wanted.insert(im.id);
                    remaining -= cost(im);
                }
            }
            let start = visible_lines.first().copied().unwrap_or_default();
            let end = visible_lines.last().copied().unwrap_or(start);
            let page = visible_lines.len();
            for (_, block) in self
                .blocks
                .range(start.saturating_sub(page)..=start.max(end).saturating_add(page))
            {
                for &id in &block.ids {
                    if wanted.contains(&id) {
                        continue;
                    }
                    if let Some(im) = self.images.iter().find(|im| im.id == id)
                        && cost(im) <= remaining
                    {
                        wanted.insert(id);
                        remaining -= cost(im);
                    }
                }
            }
        }
        terminal.retain(|id| wanted.contains(&id), out);
        for im in self.images.iter().filter(|im| wanted.contains(&im.id)) {
            terminal.ensure(im, out);
        }
    }
}

impl Image {
    fn preview(&self) -> bool {
        let mut command = if cfg!(target_os = "macos") {
            let mut command = Command::new("/usr/bin/open");
            command.args(["-a", "Preview"]);
            command
        } else {
            Command::new("xdg-open")
        };
        command
            .arg(&self.png)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    fn transmit(&self, inline: bool, out: &mut String) -> bool {
        let id = self.id;
        let path = self.png.as_os_str().as_bytes();
        if inline || path.len() > 3072 {
            let Ok(file) = File::options()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&self.png)
            else {
                return false;
            };
            let Ok(len) = file.metadata().map(|m| m.len()) else {
                return false;
            };
            if len == 0 || len > MAX_BYTES || len != self.bytes {
                return false;
            }
            let mut file = std::io::BufReader::new(file);
            let start = out.len();
            let mut data = [0; 3072];
            let mut left = len as usize;
            while left > 0 {
                let chunk = &mut data[..left.min(3072)];
                if file.read_exact(chunk).is_err() {
                    out.truncate(start);
                    return false;
                }
                let first = out.len() == start;
                left -= chunk.len();
                out.push_str("\x1b_G");
                if first {
                    let _ = write!(out, "a=t,f=100,t=d,i={id},q=2,");
                }
                let _ = write!(out, "m={};", u8::from(left > 0));
                STANDARD.encode_string(chunk, out);
                out.push_str("\x1b\\");
            }
        } else {
            let _ = write!(
                out,
                "\x1b_Ga=t,f=100,t=f,i={id},q=2;{}\x1b\\",
                STANDARD.encode(path)
            );
        }
        true
    }
}

#[derive(Default)]
pub struct TerminalImages {
    loaded: HashMap<u32, (u64, (usize, usize))>,
    zoomed: Option<u32>,
}

impl TerminalImages {
    fn ensure(&mut self, im: &Image, out: &mut String) -> bool {
        let (id, (cols, rows)) = (im.id, im.grid);
        if let Some(&(fingerprint, grid)) = self.loaded.get(&id) {
            if fingerprint != im.fingerprint {
                self.retain(|old| old != id, out);
            } else if grid == im.grid {
                return true;
            } else {
                let _ = write!(out, "\x1b_Ga=d,d=i,i={id},q=2\x1b\\");
            }
        }
        if !self.loaded.contains_key(&id)
            && !im.transmit(env::var("MDW_IMG_MEDIUM").as_deref() == Ok("d"), out)
        {
            return false;
        }
        let _ = write!(out, "\x1b_Ga=p,U=1,i={id},p=1,c={cols},r={rows},q=2\x1b\\");
        self.loaded.insert(id, (im.fingerprint, im.grid));
        true
    }

    fn retain(&mut self, keep: impl Fn(u32) -> bool, out: &mut String) {
        self.loaded.retain(|&id, _| {
            if keep(id) {
                return true;
            }
            let _ = write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\");
            false
        });
    }

    fn hide_zoom(&mut self, out: &mut String) {
        if let Some(id) = self.zoomed.take() {
            let _ = write!(out, "\x1b_Ga=d,d=i,i={id},p=2,q=2\x1b\\");
        }
    }

    pub fn clear(&mut self, out: &mut String) {
        self.hide_zoom(out);
        self.retain(|_| false, out);
    }
}

// A normal placement (p=2) crops the already-loaded image. The document's
// virtual placement (p=1) and the pager's scroll offset stay untouched.
#[derive(Debug)]
pub struct Zoom {
    index: usize,
    scale: f64,
    center: (f64, f64),
    region: (f64, f64),
    width_scale: f64,
    pane: (usize, usize),
    asked: Option<Instant>,
    owns_full: bool,
}

impl Default for Zoom {
    fn default() -> Self {
        Self {
            index: 0,
            scale: 1.,
            center: (0.5, 0.5),
            region: (1., 1.),
            width_scale: 1.,
            pane: (0, 0),
            asked: None,
            owns_full: false,
        }
    }
}

fn rex_zoom(on: bool) -> bool {
    let Some(block) = env::var_os("REX_BLOCK").filter(|s| !s.is_empty()) else {
        return false;
    };
    Command::new("rex")
        .args(["zoom", "-b"])
        .arg(block)
        .arg(if on { "--on" } else { "--off" })
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

impl Zoom {
    fn full(&mut self, on: bool) {
        if on && !self.owns_full && rex_zoom(true) {
            self.asked = Some(Instant::now());
        } else if !on && self.owns_full {
            rex_zoom(false);
            self.owns_full = false;
            self.asked = None;
        }
    }

    fn pan(&mut self, x: f64, y: f64) {
        self.center.0 += x * self.region.0 / 3.;
        self.center.1 += y * self.region.1 / 3.;
    }

    pub fn key(&mut self, key: &str, media: &Media) -> bool {
        let count = media.images.len();
        if self.index >= count {
            return false;
        }
        let magnified = self.scale > 1.;
        match key {
            "+" | "=" => {
                self.scale = if self.scale < 2. {
                    self.scale + 0.5
                } else {
                    self.scale * 1.5
                }
            }
            "-" | "_" => {
                self.scale = if self.scale <= 2. {
                    self.scale - 0.5
                } else {
                    self.scale / 1.5
                }
            }
            "0" => self.scale = 1.,
            "w" | "W" => {
                self.scale = self.width_scale;
                self.center = (0., 0.);
            }
            "f" | "F" => self.full(!self.owns_full),
            "o" | "O" => {
                media.images[self.index].preview();
            }
            "k" | "Up" | "WheelUp" | "ScrollUp" => self.pan(0., -1.),
            "j" | "Down" | " " | "Space" | "WheelDown" | "ScrollDown" => self.pan(0., 1.),
            "h" => self.pan(-1., 0.),
            "l" => self.pan(1., 0.),
            "Left" if magnified => self.pan(-1., 0.),
            "Right" if magnified => self.pan(1., 0.),
            "z" | "Z" | "n" | "Right" | "N" | "Left" => {
                let step = if matches!(key, "N" | "Left") {
                    count - 1
                } else {
                    1
                };
                self.index = (self.index + step) % count;
                self.scale = 1.;
                self.center = (0.5, 0.5);
            }
            _ => return false,
        }
        self.scale = self.scale.clamp(1., 16.);
        true
    }

    pub fn draw(
        &mut self,
        media: &Media,
        terminal: &mut TerminalImages,
        cols: usize,
        rows: usize,
        out: &mut String,
    ) -> String {
        terminal.hide_zoom(out);
        let Some(im) = media.images.get(self.index) else {
            return String::new();
        };
        if !terminal.loaded.contains_key(&im.id) {
            terminal.retain(|_| false, out);
        }
        if !terminal.ensure(im, out) {
            return "Image unavailable".to_string();
        }
        // Never undo a pane that was already maximized by the user. Rex
        // does not expose a query, so claim it only after observing growth.
        if let Some(asked) = self.asked
            && self.pane != (0, 0)
        {
            if asked.elapsed().as_secs_f32() > 1.5 {
                self.asked = None;
            } else if cols > self.pane.0 || rows > self.pane.1 {
                self.owns_full = true;
                self.asked = None;
            }
        }
        self.pane = (cols, rows);
        let (cols, rows) = (cols.max(1), rows.saturating_sub(2).max(1));
        let (cw, ch) = cell_pixels();
        let (w, h) = im.size;
        let width = cols as f64 * cw as f64 / w as f64;
        let fit = width.min(rows as f64 * ch as f64 / h as f64).min(8.);
        self.width_scale = width / fit;
        let scale = fit * self.scale;
        let dimension = |pixels: usize, cells: usize, unit: usize, center: &mut f64| {
            let full = (pixels as f64 * scale / unit as f64).round().max(1.);
            let visible = (full as usize).min(cells);
            let span = (pixels as f64 * visible as f64 / full)
                .round()
                .clamp(1., pixels as f64);
            let offset = (*center * pixels as f64 - span / 2.)
                .round()
                .clamp(0., pixels as f64 - span);
            *center = (offset + span / 2.) / pixels as f64;
            (visible, offset as usize, span as usize)
        };
        let (c, x, sw) = dimension(w, cols, cw, &mut self.center.0);
        let (r, y, sh) = dimension(h, rows, ch, &mut self.center.1);
        self.region = (sw as f64 / w as f64, sh as f64 / h as f64);
        let id = im.id;
        let _ = write!(
            out,
            "\x1b[{};{}H\x1b_Ga=p,i={id},p=2,c={c},r={r}",
            (rows - r) / 2 + 1,
            (cols - c) / 2 + 1
        );
        if self.scale > 1. {
            let _ = write!(out, ",x={x},y={y},w={sw},h={sh}");
        }
        out.push_str(",C=1,q=2\x1b\\");
        terminal.zoomed = Some(id);
        let title = if im.alt.is_empty() { "image" } else { &im.alt };
        let mut footer = format!(" {title} · {}/{}", self.index + 1, media.images.len());
        if self.scale > 1. {
            let _ = write!(footer, " · {:.1}x", self.scale);
        }
        footer.push_str(" · +/- size · w width");
        if self.scale > 1. {
            footer.push_str(" · arrows pan · 0 fit");
        }
        if media.images.len() > 1 {
            footer.push_str(" · z next · N back");
        }
        if env::var_os("REX_BLOCK").is_some() {
            footer.push_str(" · f full");
        }
        footer.push_str(" · o Preview · q back");
        clip(&footer, cols.saturating_sub(1))
    }

    pub fn close(&mut self, terminal: &mut TerminalImages, out: &mut String) {
        terminal.hide_zoom(out);
        self.full(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn stub(path: &Path, width: u32, height: u32, bytes: usize) {
        let mut data = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        data.extend(width.to_be_bytes());
        data.extend(height.to_be_bytes());
        data.resize(bytes.max(24), 0);
        fs::write(path, data).unwrap();
    }

    #[test]
    fn only_standalone_images_and_closed_diagrams() {
        let source = "intro ![x](p)\n\n````md\n```mermaid\n![skip](p)\n```\n````\n\n    ![code](p)\n\n- list\n\n    ![include](p)\n\n~~~mermaid\ngraph LR\na --> b\n~~~\n\n```mermaid\nmissing end";
        let found = candidates(source);
        assert_eq!(
            found
                .iter()
                .map(|b| (b.line, b.consumed))
                .collect::<Vec<_>>(),
            [(12, 1), (14, 4)]
        );
        assert_eq!(found[1].items[0].1, "graph LR\na --> b");
        assert!(candidates("```mermaid\r\ngraph LR\r\n```\r\n").len() == 1);
        assert!(!Media::should_prepare("ordinary text", true));
        assert!(!Media::should_prepare(source, false));
        assert!(Media::should_prepare("<IMG src=x>", true));
    }

    #[test]
    fn image_forms_and_local_resolution() {
        assert_eq!(
            image_line(
                "[![one](foo.png)](https://example.invalid) ![two](<bar baz.png> \"caption\")"
            )
            .unwrap(),
            [
                ("one".into(), "foo.png".into()),
                ("two".into(), "bar baz.png".into())
            ]
        );
        assert_eq!(
            image_line("![one](My Folder/a.png)").unwrap()[0].1,
            "My Folder/a.png"
        );
        assert_eq!(
            image_line("<p><a href='y'><IMG alt='one two' src=\"foo.png\" /></a></p>").unwrap(),
            [("one two".into(), "foo.png".into())]
        );
        assert!(image_line("![one](foo.png) trailing words").is_none());
        assert!(image_line("<img src=a><i>text</i>").is_none());
        let base = Path::new("/tmp");
        assert!(absolute("https://example.invalid/img.png", base).is_none());
        assert!(absolute("data:image/png;base64,abc", base).is_none());
        assert_eq!(
            absolute("foo%20bar.png", base).unwrap(),
            base.join("foo bar.png")
        );
    }

    #[test]
    fn png_resize_invalidation_and_clear() {
        let dir = tempdir().unwrap();
        let image = dir.path().join("one.png");
        let doc = dir.path().join("test.md");
        let source = "![one](one.png)\n\n![one](one.png)\n\n![two](missing.png)";
        stub(&image, 1200, 900, 24);
        let prepare = |cols| Media::prepare(source, &doc, cols, 40, true, false);
        let a = prepare(90);
        assert!(a.has_images());
        assert_eq!(a.images.len(), 1);
        assert!(a.block(4).is_none());
        let rows = &a.block(0).unwrap().rows;
        assert!(rows[0].contains("\u{10eeee}\u{305}\u{305}"));
        assert!(rows.last().unwrap().contains("Image: one"));
        let mut term = TerminalImages::default();
        let mut out = String::new();
        a.sync(&mut term, &[0, 2], &mut out);
        assert_eq!(out.matches("a=t").count(), 1);
        out.clear();
        a.sync(&mut term, &[0], &mut out);
        assert!(out.is_empty());
        let b = prepare(30);
        assert_ne!(a.revision(), b.revision());
        b.sync(&mut term, &[0], &mut out);
        assert!(out.contains("d=i,") && out.contains("a=p,") && !out.contains("a=t,"));
        out.clear();
        stub(&image, 1100, 900, 25);
        let c = prepare(30);
        assert_ne!(b.revision(), c.revision());
        c.sync(&mut term, &[0], &mut out);
        assert!(out.contains("d=I,") && out.contains("a=t,"));
        out.clear();
        Media::default().sync(&mut term, &[], &mut out);
        assert!(out.contains("d=I,") && term.loaded.is_empty());
    }

    #[test]
    fn inline_chunks_roundtrip() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("a.png");
        stub(&path, 14, 50, 6145);
        let im = Image {
            id: 33,
            grid: (3, 4),
            size: (14, 50),
            png: path.clone(),
            alt: String::new(),
            fingerprint: 1,
            bytes: 6145,
        };
        let mut out = String::new();
        assert!(im.transmit(true, &mut out));
        assert!(out.starts_with("\x1b_Ga=t,f=100,t=d,i=33,q=2,m=1;"));
        let data = out
            .split_terminator("\x1b\\")
            .map(|chunk| chunk.split_once(';').unwrap().1)
            .collect::<Vec<_>>();
        assert_eq!(
            data.iter().map(|d| d.len()).collect::<Vec<_>>(),
            [4096, 4096, 4]
        );
        assert_eq!(
            STANDARD.decode(data.concat()).unwrap(),
            fs::read(path).unwrap()
        );
        assert!(out.contains("\x1b_Gm=0;"));
    }

    #[test]
    fn viewport_budget_prefers_visible_and_releases_old_images() {
        let dir = tempdir().unwrap();
        let mut source = String::new();
        for n in 0..50 {
            stub(&dir.path().join(format!("{n}.png")), 30, 30, 24);
            source.push_str(&format!("![{n}]({n}.png)\n"));
        }
        let doc = Media::prepare(&source, &dir.path().join("x.md"), 60, 30, true, false);
        let mut term = TerminalImages::default();
        let mut out = String::new();
        doc.sync(&mut term, &[0, 1, 2], &mut out);
        assert!(term.loaded.contains_key(&doc.images[0].id));
        doc.sync(&mut term, &[48, 49], &mut out);
        assert!(term.loaded.len() <= 26);
        assert!(!term.loaded.contains_key(&doc.images[0].id));
        assert!(term.loaded.contains_key(&doc.images[49].id));
        assert!(out.contains("d=I,"));
    }

    #[test]
    fn fit_width_then_pan_without_retransmitting() {
        let dir = tempdir().unwrap();
        stub(&dir.path().join("a.png"), 600, 4000, 24);
        let doc = Media::prepare(
            "![long](a.png)",
            &dir.path().join("x.md"),
            80,
            25,
            true,
            false,
        );
        let mut zoom = doc.zoom(0).unwrap();
        let mut term = TerminalImages::default();
        let mut out = String::new();
        zoom.draw(&doc, &mut term, 80, 25, &mut out);
        out.clear();
        assert!(zoom.key("w", &doc));
        zoom.draw(&doc, &mut term, 80, 25, &mut out);
        assert!(out.contains("p=2,c=80,") && out.contains(",y=0,"));
        out.clear();
        assert!(zoom.key("Down", &doc));
        zoom.draw(&doc, &mut term, 80, 25, &mut out);
        assert!(!out.contains("a=t,") && !out.contains(",y=0,"));
        assert!(!zoom.key("q", &doc));
        zoom.close(&mut term, &mut out);
        assert!(out.contains("p=2,q=2") && term.zoomed.is_none());
        assert_eq!(term.loaded.len(), 1);
    }
}
