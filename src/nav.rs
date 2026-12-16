use crate::{ink::width, render::Document};
use std::collections::{HashMap, HashSet};

/// Map the source under the reader's eyes, including a wrapped row within a
/// paragraph. Common prefix and suffix cover the typical streaming/edit cases.
#[derive(Debug, Default)]
pub struct Changes {
    pub lines: HashSet<usize>,
    pub offset: usize,
}
pub fn remap(old: &Document, new: &Document, before: &str, after: &str, top: usize) -> Changes {
    let a: Vec<_> = before.lines().collect();
    let b: Vec<_> = after.lines().collect();
    let prefix = a.iter().zip(&b).take_while(|(l, r)| l == r).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(l, r)| l == r)
        .count();
    let old_end = a.len() - suffix;
    let new_end = b.len() - suffix;
    let mut changes = Changes::default();
    if a != b {
        let mut counts = HashMap::<&str, usize>::new();
        for line in &a[prefix..old_end] {
            *counts.entry(line).or_default() += 1
        }
        for (i, s) in b[prefix..new_end].iter().enumerate() {
            if let Some(n) = counts.get_mut(s)
                && *n > 0
            {
                *n -= 1;
                continue;
            }
            if !s.trim().is_empty() {
                changes.lines.insert(i + prefix);
            }
            if changes.lines.len() > 400 {
                changes.lines.clear();
                break;
            }
        }
        if prefix == new_end {
            changes.lines.insert(prefix.min(b.len().saturating_sub(1)));
        }
    }
    if top == 0 || new.rows.is_empty() || old.rows.is_empty() {
        return changes;
    }
    let at = (top..old.rows.len())
        .find(|&i| !old.rows[i].text.is_empty() || old.rows[i].media)
        .unwrap_or(top.min(old.rows.len() - 1));
    let anchor = &old.rows[at];
    let src = anchor.line;
    let mapped = if src < prefix {
        src
    } else if src >= old_end {
        new_end + src.saturating_sub(old_end)
    } else {
        // Prefer a line with the same surrounding text when multiple edits
        // straddle the anchor or the same heading occurs repeatedly.
        (prefix..new_end)
            .filter(|i| a.get(src) == b.get(*i))
            .max_by_key(|i| {
                let score = (1..=3)
                    .map(|d| {
                        usize::from(a.get(src + d) == b.get(i + d))
                            + usize::from(src >= d && *i >= d && a[src - d] == b[i - d])
                    })
                    .sum::<usize>();
                (score, usize::MAX - src.abs_diff(*i))
            })
            .unwrap_or(src.min(new_end))
    };
    let start = new.rows.partition_point(|r| r.line < mapped);
    let end = new.rows.partition_point(|r| r.line <= mapped);
    let mut target = start;
    if start < end {
        let first = old.rows[..=at]
            .iter()
            .rposition(|r| r.line != src || (!r.media && r.text.is_empty()))
            .map_or(0, |i| i + 1)
            .min(at);
        let base = (start..end)
            .find(|i| new.rows[*i].media || !new.rows[*i].text.is_empty())
            .unwrap_or(start);
        let ordinal = at - first;
        target = (base..end)
            .filter(|&i| new.rows[i].text == anchor.text)
            .min_by_key(|&i| (i - base).abs_diff(ordinal))
            .unwrap_or_else(|| {
                let pos: usize = old.rows[first..at].iter().map(|r| width(&r.text) + 1).sum();
                let mut next = 0;
                for i in base..end {
                    next += width(&new.rows[i].text) + 1;
                    if next > pos {
                        return i;
                    }
                }
                end - 1
            });
    }
    changes.offset = target
        .saturating_sub(at.saturating_sub(top))
        .min(new.rows.len() - 1);
    changes
}

/// One logical match can span several display rows. The end byte is exclusive.
#[derive(Debug, Clone)]
pub struct Hit {
    pub start: (usize, usize),
    pub end: (usize, usize),
}
impl Hit {
    pub fn segment(&self, row: usize, text: &str) -> (usize, usize) {
        let start = if row == self.start.0 {
            self.start.1
        } else {
            text.len() - text.trim_start().len()
        };
        let end = if row == self.end.0 {
            self.end.1
        } else {
            text.len()
        };
        (start, end)
    }
}

#[derive(Default, Debug, Clone)]
pub struct Search {
    pub query: String,
    pub hits: Vec<Hit>,
    pub current: usize,
}

impl Search {
    pub fn update(&mut self, doc: &Document, near: usize) {
        self.hits.clear();
        self.current = 0;
        let needle = self.query.trim().to_lowercase();
        if needle.is_empty() {
            return;
        }

        // Reconstruct only one paragraph at a time. Track row starts so that
        // repeated or wrapped phrases stay one hit with exact highlights.
        let mut text = String::new();
        let mut starts = Vec::new();
        let mut map = Vec::new();
        let mut i = 0;
        while i < doc.rows.len() {
            let first = i;
            text.clear();
            starts.clear();
            loop {
                let row = &doc.rows[i];
                let content = row.text.trim_start();
                if let Some(join) = row.join {
                    text.push_str(join)
                }
                starts.push((text.len(), row.text.len() - content.len()));
                text.push_str(content);
                i += 1;
                if doc.rows.get(i).is_none_or(|r| r.join.is_none()) {
                    break;
                }
            }
            if text.is_empty() {
                continue;
            }
            let folded = text.to_lowercase();
            let mut found = folded.match_indices(&needle).peekable();
            if found.peek().is_none() {
                continue;
            }
            // Lowercasing can expand a Unicode scalar. Map those bytes back
            // to complete characters in the original display text.
            map.clear();
            if !text.is_ascii() {
                for (pos, c) in text.char_indices() {
                    let len = c.to_lowercase().map(char::len_utf8).sum();
                    map.extend(std::iter::repeat_n((pos, pos + c.len_utf8()), len));
                }
            }
            let locate = |pos: usize| {
                let n = starts
                    .partition_point(|(start, _)| *start <= pos)
                    .saturating_sub(1);
                (first + n, starts[n].1 + pos.saturating_sub(starts[n].0))
            };
            for (pos, _) in found {
                let (begin, end) = if map.is_empty() {
                    (pos, pos + needle.len())
                } else if let (Some(a), Some(b)) = (map.get(pos), map.get(pos + needle.len() - 1)) {
                    (a.0, b.1)
                } else {
                    continue;
                };
                let (last, byte) = locate(end - 1);
                self.hits.push(Hit {
                    start: locate(begin),
                    end: (last, byte + 1),
                });
            }
        }
        self.current = self.hits.partition_point(|h| h.start.0 < near);
        if self.current >= self.hits.len() {
            self.current = 0
        }
    }
    pub fn advance(&mut self, back: bool) {
        let n = self.hits.len();
        if n > 0 {
            self.current = (self.current + if back { n - 1 } else { 1 }) % n
        }
    }
    pub fn active(&self) -> Option<usize> {
        self.hits.get(self.current).map(|h| h.start.0)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{media::Media, render::Renderer};
    fn doc(s: &str, w: usize) -> Document {
        Renderer::new("/x".as_ref()).render(s, w, true, &Media::default())
    }
    #[test]
    fn holds_when_fifty_lines_arrive() {
        let a = "# Book\n\nFirst section.\n\n## Here\n\nSecond section.\n\nEnd";
        let b = a.replace("First section.", &"Extra prose.\n\n".repeat(50));
        let old = doc(a, 58);
        let new = doc(&b, 58);
        let diff = remap(&old, &new, a, &b, 6);
        assert_eq!(new.rows[diff.offset].text.as_ref(), "Second section.");
        assert_eq!(diff.lines.len(), 50);
    }
    #[test]
    fn search_crosses_soft_wraps_only() {
        let source =
            "- İSTANBUL café averylongwordindeed there\n- gap\n\ncafé  \naverylongwordindeed";
        let mut search = Search {
            query: "café averylongwordindeed".into(),
            ..Default::default()
        };
        for width in [7, 9, 12, 21, 80] {
            let document = doc(source, width);
            search.update(&document, 0);
            assert_eq!(search.hits.len(), 1, "{width}");
            let hit = &search.hits[0];
            let mut matched = String::new();
            for row in hit.start.0..=hit.end.0 {
                let r = &document.rows[row];
                let (start, end) = hit.segment(row, &r.text);
                if row > hit.start.0 {
                    matched.push_str(r.join.unwrap())
                }
                matched.push_str(&r.text[start..end]);
            }
            assert_eq!(matched, search.query);
        }
    }
    #[test]
    fn wraps_and_repeats() {
        let s = "# Book\n\nsame\n\nChapter\n\nsame\n\nSecond paragraph has many words and the main point is here.";
        let old = doc(s, 18);
        let new = doc(s, 40);
        let c = remap(&old, &new, s, s, 9);
        assert_eq!(new.rows[c.offset].line, 8);
        let mut search = Search {
            query: "same".into(),
            ..Default::default()
        };
        search.update(&new, 5);
        assert_eq!(search.active(), Some(6));
        search.advance(false);
        assert_eq!(search.active(), Some(2));
    }
}
