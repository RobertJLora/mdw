//! Small, deterministic lexer for terminal code snippets. Keep unknown syntax
//! intact, including whitespace, and never shell out to a highlighter.
use crate::ink::{Color, Ink, Rich, Style, clean};

pub fn highlight(s: &str, lang: &str, ink: Ink) -> (Rich, Color) {
    let source = clean(&s.replace('\t', "    ")).into_owned();
    let mut rich = Rich::default();
    let shell = matches!(lang, "shell" | "bash" | "sh" | "zsh" | "fish" | "console");
    if matches!(lang, "diff" | "patch") {
        let (color, bg) = if source.starts_with("+++ ") || source.starts_with("--- ") {
            (ink.strong, ink.code.bg)
        } else {
            match source.as_bytes().first() {
                Some(b'+') => (ink.code.add, ink.code.add_bg),
                Some(b'-') => (ink.code.remove, ink.code.remove_bg),
                Some(b'@') => (ink.title, ink.code.bg),
                _ => (ink.body, ink.code.bg),
            }
        };
        rich.push(&source, &Style::fg(color));
        return (rich, bg);
    }
    let command = source.trim_start();
    let mut rest = source.as_str();
    while !rest.is_empty() {
        let first = rest.chars().next().unwrap();
        let mut next = first.len_utf8();
        let mut color = ink.body;
        if rest.starts_with("//")
            || (first == '#' && !matches!(lang, "c" | "cpp" | "rust" | "rs" | "css"))
            || (rest.starts_with("--") && matches!(lang, "sql" | "lua" | "hs"))
        {
            next = rest.len();
            color = ink.dim;
        } else if matches!(first, '"' | '\'' | '`') {
            color = ink.link;
            let mut escaped = false;
            for ch in rest[next..].chars() {
                next += ch.len_utf8();
                if !escaped && ch == first {
                    break;
                }
                escaped = !escaped && ch == '\\';
            }
        } else if first.is_ascii_digit() {
            next = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_'))
                .unwrap_or(rest.len());
            color = ink.warm;
        } else if first.is_alphabetic() || first == '_' || (first == '-' && shell) {
            next = rest
                .find(|c: char| !(c.is_alphanumeric() || c == '_' || (shell && c == '-')))
                .unwrap_or(rest.len());
            let token = &rest[..next];
            color = match token {
                "def" | "let" | "pub" | "as" | "mut" | "async" | "if" | "elif" | "else" | "fn"
                | "const" | "var" | "function" | "class" | "import" | "use" | "return"
                | "match" | "from" | "in" | "for" | "while" | "type" | "impl" | "enum"
                | "struct" | "try" | "catch" | "except" | "with" | "await" | "yield" | "export"
                | "new" | "and" | "or" | "not" | "pass" | "break" | "continue" | "SELECT"
                | "FROM" | "WHERE" | "GROUP" | "BY" | "ORDER" | "JOIN" | "ON" | "AS" => ink.title,
                "true" | "false" | "null" | "True" | "False" | "None" | "Some" | "Ok" | "Err"
                | "self" => ink.warm,
                _ if rest[next..].starts_with(['(', '!'])
                    || (shell && !token.starts_with('-') && rest.len() == command.len()) =>
                {
                    ink.accent
                }
                _ if rest[next..].starts_with(':')
                    || (shell && first == '-')
                    || (lang == "toml" && rest[next..].trim_start().starts_with('=')) =>
                {
                    ink.code.key
                }
                _ => ink.code.variable,
            }
        } else if first.is_ascii_punctuation() {
            color = ink.dim
        }
        rich.push(&rest[..next], &Style::fg(color));
        rest = &rest[next..]
    }
    (rich, ink.code.bg)
}
