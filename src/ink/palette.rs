//! Optional day and night colors, read once from a JSON file.
//! Files contain only hex colors. Never pass a theme string to the terminal.
use super::{CodeInk, Ink};
use serde_json::Value;
use std::{
    collections::HashMap,
    env, fs,
    io::Read,
    path::PathBuf,
    sync::{LazyLock, OnceLock},
};

const LIMIT: u64 = 16 * 1024;
type Colors = HashMap<&'static str, String>;

fn parse_mode(mode: &Value) -> Option<Colors> {
    let mut colors = Colors::new();
    for key in [
        "body", "strong", "dim", "rule", "title", "accent", "warm", "link", "select", "search",
        "code", "variable", "key", "add", "add_bg", "del", "del_bg",
    ] {
        let hex = mode.get(key)?.as_str()?.strip_prefix('#')?;
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let [_, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
        let kind = match key {
            "select" | "search" | "code" | "add_bg" | "del_bg" => 48,
            _ => 38,
        };
        colors.insert(key, format!("\x1b[{kind};2;{r};{g};{b}m"));
    }
    Some(colors)
}

fn parse(data: &[u8]) -> Option<[Colors; 2]> {
    let json: Value = serde_json::from_slice(data).ok()?;
    Some([
        parse_mode(json.get("Day")?)?,
        parse_mode(json.get("Night")?)?,
    ])
}

fn load() -> Option<[Colors; 2]> {
    let path = match env::var_os("MDW_PALETTE") {
        Some(s) if s.is_empty() || s == "default" => return None,
        Some(s) => PathBuf::from(s),
        None => PathBuf::from(env::var_os("HOME")?).join(".config/mdw/palette.json"),
    };
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return None;
    }
    let mut buf = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(LIMIT + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > LIMIT {
        return None;
    }
    parse(&buf)
}

pub(super) fn custom(dark: bool) -> Option<Ink> {
    static PAIR: LazyLock<Option<[Colors; 2]>> = LazyLock::new(load);
    static INK: [OnceLock<Ink>; 2] = [const { OnceLock::new() }; 2];
    static CODE: [OnceLock<CodeInk>; 2] = [const { OnceLock::new() }; 2];
    let index = usize::from(dark);
    let s = &PAIR.as_ref()?[index];
    Some(*INK[index].get_or_init(|| Ink {
        body: &s["body"],
        strong: &s["strong"],
        dim: &s["dim"],
        faint: &s["rule"],
        title: &s["title"],
        accent: &s["accent"],
        warm: &s["warm"],
        link: &s["link"],
        select: &s["select"],
        search: &s["search"],
        code: CODE[index].get_or_init(|| CodeInk {
            bg: &s["code"],
            variable: &s["variable"],
            key: &s["key"],
            add: &s["add"],
            add_bg: &s["add_bg"],
            remove: &s["del"],
            remove_bg: &s["del_bg"],
        }),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    const WILLOW: &[u8] = include_bytes!("../../examples/palette.json");

    #[test]
    fn both_modes_use_their_own_foregrounds_and_fills() {
        let [day, night] = parse(WILLOW).unwrap();
        assert_eq!(day["title"], "\x1b[38;2;161;70;89m");
        assert_eq!(day["select"], "\x1b[48;2;226;238;217m");
        assert_eq!(night["body"], "\x1b[38;2;234;226;217m");
        assert_eq!(night["code"], "\x1b[48;2;64;50;57m");
    }

    #[test]
    fn one_missing_or_invalid_role_rejects_the_whole_pair() {
        for bad in [
            "#abcdef\x1b[2J",
            "#abczef",
            "#123",
            "abcdef",
            "+abcde",
            "#ABCDEF00",
        ] {
            let mut p: Value = serde_json::from_slice(WILLOW).unwrap();
            p["Night"]["title"] = bad.into();
            assert!(parse(&serde_json::to_vec(&p).unwrap()).is_none());
        }
        assert!(parse(br#"{"Day": {}, "Night": {}}"#).is_none());
        assert!(parse(b"not json").is_none());
    }
}
