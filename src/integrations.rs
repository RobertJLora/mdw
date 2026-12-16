//! Saved positions, tasks, links, splits, editors, and the clipboard.
use pulldown_cmark::{Event, Parser, Tag};
use std::env;
use std::ffi::OsStr;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::NamedTempFile;

pub(crate) fn home() -> io::Result<PathBuf> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("HOME is unset or relative"))
}

fn setting(name: &str) -> Option<String> {
    env::var(name).ok().filter(|s| !s.trim().is_empty())
}

fn state_dir() -> io::Result<PathBuf> {
    let dir = home()?.join(".local/state/mdw");
    DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    Ok(dir)
}

fn offset_file(path: &Path) -> io::Result<PathBuf> {
    let key = md5::compute(path.canonicalize()?.as_os_str().as_bytes());
    Ok(state_dir()?.join(format!("{key:x}.v2.off")))
}

pub fn load_offset(path: &Path) -> usize {
    offset_file(path)
        .and_then(fs::read_to_string)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or_default()
}

pub fn save_offset(path: &Path, offset: usize) -> io::Result<()> {
    let dest = offset_file(path)?;
    let mut tmp = NamedTempFile::new_in(dest.parent().unwrap())?;
    writeln!(tmp, "{offset}")?;
    tmp.persist(dest)?;
    Ok(())
}

fn executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The Markdown exactly as written, without blank lines around it.
/// The bounds are zero-based source lines. Include subheadings, excluding the
/// selected heading and the first heading of equal or higher rank after it.
pub fn section_text(source: &str, heading_index: usize, end_exclusive: usize) -> String {
    let line = source
        .split_inclusive('\n')
        .take(heading_index)
        .map(str::len)
        .sum::<usize>();
    let next = source[line..]
        .find('\n')
        .map_or(source.len(), |n| line + n + 1);
    // A heading can span several lines when it's underlined with === or ---.
    let start = Parser::new_ext(source, crate::render::OPTIONS)
        .into_offset_iter()
        .take_while(|(_, range)| range.start < next)
        .find(|(event, range)| {
            range.start >= line && matches!(event, Event::Start(Tag::Heading { .. }))
        })
        .map_or(heading_index, |(_, range)| {
            heading_index + source[range].trim_end().matches('\n').count()
        })
        .saturating_add(1);
    let lines: Vec<_> = source
        .lines()
        .skip(start)
        .take(end_exclusive.saturating_sub(start))
        .collect();
    let blank = |line: &&str| line.trim().is_empty();
    let Some(first) = lines.iter().position(|line| !blank(line)) else {
        return String::new();
    };
    let last = lines.iter().rposition(|line| !blank(line)).unwrap_or(first);
    format!("{}\n", lines[first..=last].join("\n"))
}

/// Validate against the exact source the reader displayed, including line endings.
/// A one-byte positioned write keeps the inode, permissions, extended attributes,
/// CRLFs, and final newline intact. Never truncate a file to change a checkbox.
pub fn toggle_task(path: &Path, original: &str, line_index: usize) -> io::Result<()> {
    // Markdown also ends lines at a bare carriage return, but line numbers here
    // only count newlines, so the wrong task could match.
    if original.replace("\r\n", "").contains('\r') {
        return Err(io::Error::other("tasks need LF or CRLF line endings"));
    }
    let start: usize = original
        .split_inclusive('\n')
        .take(line_index)
        .map(str::len)
        .sum();
    let end = start
        + original[start..]
            .find('\n')
            .unwrap_or(original.len() - start);
    let marker = Parser::new_ext(original, crate::render::OPTIONS)
        .into_offset_iter()
        .find_map(|(event, range)| {
            if !matches!(event, Event::TaskListMarker(_))
                || range.start < start
                || range.start >= end
            {
                return None;
            }
            let at = range.start + original[range].find('[')?;
            match original.as_bytes().get(at..at + 3)? {
                b"[ ]" => Some((at + 1, b'x')),
                b"[x]" | b"[X]" => Some((at + 1, b' ')),
                _ => None,
            }
        })
        .ok_or_else(|| io::Error::other("no task on the selected line"))?;

    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::other("tasks require a regular file"));
    }
    file.try_lock()?;
    let mut disk = Vec::new();
    Read::by_ref(&mut file)
        .take(original.len() as u64 + 1)
        .read_to_end(&mut disk)?;
    let current = path.symlink_metadata()?;
    if disk != original.as_bytes() || (meta.dev(), meta.ino()) != (current.dev(), current.ino()) {
        return Err(io::Error::other("file changed, reload before toggling"));
    }
    file.write_all_at(&[marker.1], marker.0 as u64)
}

fn markdown(path: &Path) -> bool {
    path.is_absolute()
        && path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("md"))
        && !path.to_string_lossy().chars().any(char::is_control)
        && path.is_file()
}

/// Local Markdown files this document links to, plus a count of links that
/// matched nothing. Set MDW_LINK_ROOT to also search one folder by path suffix.
pub fn links(path: &Path) -> io::Result<(Vec<PathBuf>, usize)> {
    let mut cmd = Command::new("python3");
    // The resolver only uses the standard library. Isolated mode keeps the
    // document's folder off Python's import path.
    cmd.args(["-I", "-c", include_str!("../lib/mdw/links.py")]);
    let result = cmd.arg("list").arg(path).output()?;
    if !result.status.success() {
        return Err(io::Error::other("local link lookup failed"));
    }
    let mut docs = Vec::new();
    let mut missing = 0;
    for line in String::from_utf8_lossy(&result.stdout).lines() {
        let mut fields = line.split('\t');
        if let (Some(_), Some("ok"), Some(raw), Some(_), None) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) && markdown(Path::new(raw))
        {
            docs.push(PathBuf::from(raw));
        } else {
            missing += 1;
        }
    }
    Ok((docs, missing))
}

pub fn open_split(path: &Path) -> io::Result<String> {
    let path = path.canonicalize()?;
    if !markdown(&path) {
        return Err(io::Error::other(
            "only local Markdown files can open in a split",
        ));
    }
    launch(&path, Launch::Below)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    Right,
    Below,
    Window,
}

// Always pass the document as one argument, even when its filename contains
// quotes or shell syntax.
pub fn launch(path: &Path, dest: Launch) -> io::Result<String> {
    let block = setting("REX_BLOCK");
    let ghostty = block.is_none() && setting("TERM_PROGRAM").as_deref() == Some("ghostty");
    let label = path.file_stem().unwrap_or_default().to_string_lossy();
    let label = crate::ink::clean(&label);
    let mut cmd;
    let message;
    if let Some(block) = block {
        cmd = Command::new("rex");
        let location = match dest {
            Launch::Window => {
                cmd.args(["run", "-s", &block]);
                "in a new tab"
            }
            Launch::Right => {
                cmd.args(["split", "-b", &block, "--split=right", "--ratio", "45"]);
                "to the right"
            }
            Launch::Below => {
                cmd.args(["split", "-b", &block, "--split=below", "--ratio", "50"]);
                "below"
            }
        };
        cmd.arg(format!("--label={label}"))
            .args(["--focus=false", "--shell=none", "--"])
            .arg(env::current_exe()?)
            .arg(path);
        message = Some(format!("Opened {label} {location}"));
    } else if ghostty {
        let tty = Command::new("tty")
            .stdin(Stdio::inherit())
            .output()
            .ok()
            .filter(|t| t.status.success())
            .map(|t| String::from_utf8_lossy(&t.stdout).trim().to_owned())
            .unwrap_or_default();
        cmd = Command::new("osascript");
        cmd.args([
            "-e",
            include_str!("../lib/mdw/ghostty.applescript"),
            if dest == Launch::Window {
                "window"
            } else {
                "split"
            },
        ])
        .arg(env::current_exe()?)
        .arg(path)
        .arg(path.parent().unwrap())
        .arg(tty);
        for (k, v) in env::vars_os() {
            let key = k.to_string_lossy();
            if key == "PATH" || key.starts_with("MDW_") {
                let mut pair = k;
                pair.push("=");
                pair.push(v);
                cmd.arg(pair);
            }
        }
        message = None;
    } else {
        return Err(io::Error::other(format!(
            "Open in Ghostty or Rex, or run mdw {}",
            shell_words::quote(&path.to_string_lossy())
        )));
    }
    let output = cmd.output()?;
    let success = output.status.success();
    if success && let Some(message) = message {
        return Ok(message);
    }
    let stream = if !success && !output.stderr.is_empty() {
        &output.stderr
    } else {
        &output.stdout
    };
    let answer = String::from_utf8_lossy(stream);
    let detail = answer.lines().last().unwrap_or(if success {
        "Opened"
    } else {
        "Could not open viewer"
    });
    let text = crate::ink::clean(detail).into_owned();
    if success {
        Ok(text)
    } else {
        Err(io::Error::other(text))
    }
}

fn command(value: &str) -> io::Result<Command> {
    let args = shell_words::split(value).map_err(|_| io::Error::other("invalid editor quoting"))?;
    let (program, rest) = args
        .split_first()
        .ok_or_else(|| io::Error::other("empty editor"))?;
    let mut cmd = Command::new(program);
    cmd.args(rest);
    Ok(cmd)
}

fn program(cmd: &Command) -> &str {
    Path::new(cmd.get_program())
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default()
}

fn is_opener(cmd: &Command) -> bool {
    matches!(program(cmd), "open" | "xdg-open")
}

fn terminal_editor() -> io::Result<Command> {
    for name in ["MDW_EDITOR", "EDITOR", "VISUAL"] {
        if let Some(value) = setting(name) {
            let cmd = command(&value)?;
            if name == "MDW_EDITOR" || !is_opener(&cmd) {
                return Ok(cmd);
            }
        }
    }
    let search = env::var_os("PATH").unwrap_or_default();
    for name in ["micro", "nano", "vi"] {
        if let Some(exe) = env::split_paths(&search)
            .map(|p| p.join(name))
            .find(|p| executable(p))
        {
            return Ok(Command::new(exe));
        }
    }
    Err(io::Error::other("no terminal editor found"))
}

/// The caller suspends and restores terminal modes around this call.
pub fn edit(path: &Path, line_1based: usize) -> io::Result<()> {
    let mut cmd = terminal_editor()?;
    let path = path.canonicalize()?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("no filename"))?;
    let line = format!("+{line_1based}");
    cmd.current_dir(path.parent().unwrap());
    if line_1based > 0 && matches!(program(&cmd), "nano" | "vim" | "vi" | "nvim") {
        cmd.arg(&line);
    }
    cmd.arg(Path::new(".").join(name));
    if line_1based > 0 && program(&cmd) == "micro" {
        cmd.arg(line);
    }
    if !cmd.status()?.success() {
        return Err(io::Error::other("editor exited unsuccessfully"));
    }
    Ok(())
}

pub fn open_gui(path: &Path) -> io::Result<()> {
    let mut cmd = if let Some(value) = setting("MDW_GUI_EDITOR") {
        command(&value)?
    } else {
        setting("EDITOR")
            .and_then(|s| command(&s).ok())
            .filter(is_opener)
            .unwrap_or_else(|| {
                Command::new(if cfg!(target_os = "macos") {
                    "open"
                } else {
                    "xdg-open"
                })
            })
    };
    if !cmd.arg(path.canonicalize()?).output()?.status.success() {
        return Err(io::Error::other("could not open the file in a GUI editor"));
    }
    Ok(())
}

fn pipe_text(cmd: &mut Command, text: &str) -> io::Result<()> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let write = child.stdin.take().unwrap().write_all(text.as_bytes());
    let status = child.wait()?;
    write?;
    if !status.success() {
        return Err(io::Error::other("copy helper failed"));
    }
    Ok(())
}

pub(crate) fn clipboard(text: &str) -> io::Result<()> {
    if text.trim().is_empty() {
        return Err(io::Error::other("nothing to copy"));
    }
    let mut cmd = if cfg!(target_os = "macos") {
        Command::new("/usr/bin/pbcopy")
    } else if env::var_os("WAYLAND_DISPLAY").is_some() {
        Command::new("wl-copy")
    } else {
        let mut cmd = Command::new("xclip");
        cmd.args(["-selection", "clipboard"]);
        cmd
    };
    pipe_text(&mut cmd, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::tempdir;

    #[test]
    fn section_excludes_heading_and_preserves_nested_content() {
        let doc = "intro\n## Heading\r\n> **Body**\r\n>\r\n### Child\nMore\n## Next\nOther";
        assert_eq!(section_text(doc, 1, 6), "> **Body**\n>\n### Child\nMore\n");
        let underlined = "First\nSecond\n===\n\nBody\n";
        assert_eq!(section_text(underlined, 0, usize::MAX), "Body\n");
        let footnote = "Text[^1]\n\n[^1]: Note\n\n    Title\n    ===\n\n    Body\n";
        assert_eq!(section_text(footnote, 4, usize::MAX), "    Body\n");
        let code = "# A\n\n    indented(**kw)\n\n```py\n> 2**3\n```\n\n";
        assert_eq!(
            section_text(code, 0, usize::MAX),
            "    indented(**kw)\n\n```py\n> 2**3\n```\n"
        );
        assert_eq!(section_text(doc, 6, usize::MAX), "Other\n");
    }

    #[test]
    fn task_changes_one_byte_and_refuses_stale_or_non_task_lines() -> io::Result<()> {
        let dir = tempdir()?;
        let path = dir.path().join("tasks.md");
        let text = "é 🌸\r\n\r\n~~~\r\n- [ ] example\r\n~~~\r\n- [X] Done\r\n  - [ ] 下";
        fs::write(&path, text)?;
        let inode = path.metadata()?.ino();
        for line in [0, 3, 7, usize::MAX] {
            assert!(toggle_task(&path, text, line).is_err());
        }
        toggle_task(&path, text, 6)?;
        let changed = text.replace("[ ] 下", "[x] 下");
        assert_eq!(fs::read_to_string(&path)?, changed);
        assert!(toggle_task(&path, text, 5).is_err());
        toggle_task(&path, &changed, 5)?;
        assert_eq!(fs::read_to_string(&path)?, changed.replace("[X]", "[ ]"));
        assert_eq!(path.metadata()?.ino(), inode);
        let bare = "- [ ] First\r- [ ] Second\r";
        fs::write(&path, bare)?;
        assert!(toggle_task(&path, bare, 0).is_err());
        assert_eq!(fs::read_to_string(&path)?, bare);
        Ok(())
    }

    #[test]
    fn task_rejects_symlink_and_locked_file() -> io::Result<()> {
        let dir = tempdir()?;
        let text = "- [ ] unchanged";
        let target = dir.path().join("tasks.md");
        let alias = dir.path().join("alias.md");
        fs::write(&target, text)?;
        symlink(&target, &alias)?;
        assert!(toggle_task(&alias, text, 0).is_err());
        let file = OpenOptions::new().write(true).open(&target)?;
        file.lock()?;
        assert!(toggle_task(&target, text, 0).is_err());
        assert_eq!(fs::read_to_string(&target)?, text);
        Ok(())
    }

    #[test]
    fn editor_arguments_do_not_use_a_shell() -> io::Result<()> {
        let cmd = command("open -a 'Two Words' '$HOME'")?;
        assert!(is_opener(&cmd));
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            ["-a", "Two Words", "$HOME"]
        );
        assert!(command("vim 'oops").is_err());
        Ok(())
    }
}
