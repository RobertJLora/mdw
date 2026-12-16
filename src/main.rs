mod app;
mod ink;
mod integrations;
mod media;
mod menu;
mod nav;
mod render;
mod runtime;
mod screen;
mod syntax;
mod table;
mod watch;

use integrations::Launch;
use std::{
    env,
    io::{self, IsTerminal},
    path::PathBuf,
    process::ExitCode,
};
const HELP: &str = "mdw    Live Markdown reader

Usage    mdw [options] FILE

  --plain     Print once without terminal styling
  --print     Print once, even in a terminal
  --follow    Keep printing changes when piped
  --split     Open the file in a split to the right in Ghostty or Rex
  --window    Open the file in a new terminal window
  --version   Show this build

Reader   ? commands   F focus   w live     t contents   / search   q quit
         x tasks      c copy    l links    z zoom       e edit     r reload";
fn run() -> io::Result<()> {
    let mut path = None;
    let (mut plain, mut print, mut follow) = (false, false, false);
    let mut options = true;
    let mut launch = None;
    for arg in env::args_os().skip(1) {
        if options
            && let Some(s) = arg.to_str()
            && s.starts_with('-')
        {
            match s {
                "--" => options = false,
                "--version" | "-V" => {
                    println!("mdw {}", env!("CARGO_PKG_VERSION"));
                    return Ok(());
                }
                "--help" | "-h" => {
                    println!("{HELP}");
                    return Ok(());
                }
                "--plain" => plain = true,
                "--print" => print = true,
                "--follow" => follow = true,
                "--split" => launch = Some(Launch::Right),
                "--window" => launch = Some(Launch::Window),
                _ => {
                    return Err(io::Error::other(format!(
                        "unknown option {s}. Try mdw --help"
                    )));
                }
            }
        } else if path.replace(PathBuf::from(arg)).is_some() {
            return Err(io::Error::other("expected one Markdown file"));
        }
    }
    let Some(requested) = path else {
        println!("{HELP}");
        return Ok(());
    };
    let path = requested
        .canonicalize()
        .map_err(|e| io::Error::new(e.kind(), format!("{} · {e}", requested.display())))?;
    if !path.is_file() {
        return Err(io::Error::other("expected a regular file"));
    }
    if let Some(where_to) = launch {
        println!("{}", integrations::launch(&path, where_to)?);
        return Ok(());
    }
    if !plain && !print && io::stdin().is_terminal() && io::stdout().is_terminal() {
        app::interactive(path)
    } else {
        app::print_doc(
            path,
            plain || env::var_os("NO_COLOR").is_some(),
            follow || (!print && runtime::enabled("MDW_FOLLOW", false)),
        )
    }
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("mdw: {}", ink::clean(&e.to_string()));
            ExitCode::FAILURE
        }
    }
}
