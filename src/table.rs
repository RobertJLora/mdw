//! Wrap cells independently, preserving Markdown alignment. When useful columns
//! no longer fit, turn each row into a record instead of splitting the grid.
use crate::ink::{Ink, Line, Rich, Style, width};
use pulldown_cmark::Alignment;

pub type Record = (usize, Vec<Rich>);

pub fn layout(records: &[Record], align: &[Alignment], w: usize, ink: Ink) -> Vec<(usize, Line)> {
    let n = align.len();
    if records.is_empty() || n == 0 {
        return vec![];
    }
    let mut desired = vec![1; n];
    let mut floor = vec![1; n];
    for (_, cells) in records {
        for (i, c) in cells.iter().take(n).enumerate() {
            for s in c.text.lines() {
                desired[i] = desired[i].max(width(s));
                let word = s.split_whitespace().map(width).max().unwrap_or(1);
                floor[i] = floor[i].max(word.min(10));
            }
        }
    }
    for i in 0..n {
        floor[i] = floor[i].max(7.min(desired[i])).max(2)
    }
    let gap = if w >= 72 && desired.iter().sum::<usize>() + 3 * n < w {
        3
    } else {
        2
    };
    let budget = w.saturating_sub((n - 1) * gap);
    if floor.iter().sum::<usize>() > budget {
        return stacked(records, w, ink);
    }
    let mut widths = floor;
    let mut free = budget - widths.iter().sum::<usize>();
    while free > 0 {
        let Some(i) = (0..n)
            .filter(|i| desired[*i] > widths[*i])
            .max_by_key(|i| desired[*i] - widths[*i])
        else {
            break;
        };
        widths[i] += 1;
        free -= 1;
    }
    // Tables with very short values should still read as a group.
    if n > 1 {
        widths[0] += free.min(w / 5)
    }
    let mut result = Vec::new();
    for (r, (source, cells)) in records.iter().enumerate() {
        let rows: Vec<_> = cells
            .iter()
            .zip(&widths)
            .map(|(c, cols)| c.wrap(*cols, false))
            .collect();
        let height = rows.iter().map(Vec::len).max().unwrap_or(1);
        for y in 0..height {
            let mut line = Line::default();
            for (i, cols) in widths.iter().enumerate() {
                let content = rows.get(i).and_then(|col| col.get(y));
                let room = cols.saturating_sub(content.map_or(0, |l| width(&l.text)));
                let pad = match align[i] {
                    Alignment::Right => room,
                    Alignment::Center => room / 2,
                    _ => 0,
                };
                line.spaces(pad);
                if let Some(c) = content {
                    line.append(c)
                }
                if i + 1 < n {
                    line.spaces(room - pad + gap)
                }
            }
            result.push((*source, line));
        }
        if r == 0 {
            let len = widths.iter().sum::<usize>() + (n - 1) * gap;
            result.push((*source, Line::new(&"─".repeat(len), ink.faint)));
        }
    }
    result
}
fn stacked(records: &[Record], w: usize, ink: Ink) -> Vec<(usize, Line)> {
    let mut out = Vec::new();
    let (src, header) = &records[0];
    let labels: Vec<_> = header
        .iter()
        .map(|h| {
            let name = h.text.split_whitespace().collect::<Vec<_>>().join(" ");
            crate::ink::ellipsis(&name, w.saturating_sub(6).clamp(4, 32))
        })
        .collect();
    if records.len() == 1 || labels.iter().any(|label| label.ends_with('…')) {
        for cell in header {
            out.extend(cell.wrap(w, false).into_iter().map(|l| (*src, l)));
        }
        if records.len() > 1 {
            out.push((*src, Line::default()))
        }
    }
    let label_width = labels.iter().map(|s| width(s)).max().unwrap_or(0);
    for (idx, (src, record)) in records.iter().skip(1).enumerate() {
        if idx != 0 {
            out.push((*src, Line::default()))
        }
        for (i, c) in record.iter().enumerate() {
            let name = labels.get(i).map_or("", String::as_str);
            let mut label = Rich::default();
            label.push(name, &Style::fg(ink.dim));
            let size = label_width;
            if size + 7 <= w {
                let mut prefix = label.slice(0..name.len());
                prefix.spaces(size - width(name) + 2);
                for (j, mut line) in c.wrap(w - size - 2, false).into_iter().enumerate() {
                    if j == 0 {
                        line.prefix(&prefix)
                    } else {
                        line.prefix(&Line::new(&" ".repeat(size + 2), ""))
                    }
                    out.push((*src, line))
                }
            } else {
                out.extend(label.wrap(w, false).into_iter().map(|l| (*src, l)));
                out.extend(c.wrap(w, false).into_iter().map(|l| (*src, l)));
            }
        }
    }
    out
}
