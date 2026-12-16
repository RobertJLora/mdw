# mdw

mdw is a live Markdown reader for the terminal. Keep a file open in one pane while you, a script, or an AI agent writes it in another. When text changes above you, the paragraph you're reading stays where it is.

![mdw holding its place while another program adds text above](docs/live.gif)

## Install

You need Rust 1.89 or later.

```sh
git clone https://github.com/RobertJLora/mdw.git
cd mdw
./install.sh
```

The script builds mdw and copies one executable to `~/.local/bin/mdw`. Use `./install.sh --prefix DIR` for another location, or `./install.sh --uninstall` to remove it.

mdw is developed on macOS. The code has Linux support, but nobody has tested it there yet. If you try it, please [open an issue](https://github.com/RobertJLora/mdw/issues) and say how it went.

## Use

```sh
mdw notes.md                    # read a file
mdw --split notes.md            # open it in a split to the right
mdw --window notes.md           # open it in a new window (a tab in Rex)
mdw --print notes.md | less -R  # print it once, with colors
mdw --plain notes.md            # print it once, as plain text
```

`--split`, `--window`, and the `l` key work in Rex and in [Ghostty](https://ghostty.org) 1.3 or later on macOS. macOS asks once for permission to control Ghostty.

Try `mdw examples/Welcome.md` for a short tour.

## Keys

| Key | Action |
| --- | --- |
| `?` | Find any command by name |
| `j` `k`, arrows, wheel | Scroll |
| `space` `b`, `d` `u` | Page or half page, down and up |
| `g` `G` | Top, bottom |
| `t` | Jump to a heading |
| `/`, `n` `N` | Search, then next and previous match |
| `w` | Follow new text as it's written |
| `x` | Check or uncheck a task in the file |
| `c` | Copy a section as Markdown |
| `l` | Open a linked Markdown file in a split |
| `z` | Zoom an image. Clicking one opens it in your image viewer |
| `e`, `o` | Edit here, or in your GUI editor |
| `F` | Hide the footer |
| `r`, `Ctrl+C` | Reload |
| `q` | Quit |

## How it behaves

* **Your place is kept.** On every change, mdw matches the old text to the new text and keeps the same paragraph in view. Changed lines get a small mark in the margin for six seconds.
* **The end is followed only if you were there.** If you're at the bottom of a long file, mdw moves down with new text. Press `w` to follow from anywhere, and scroll up to stop.
* **It reopens at the row where you left off.** If the file or the pane width changed in between, you may land somewhere else. Positions are saved in `~/.local/state/mdw`.
* **Checking a task changes one character.** mdw compares the file on disk with what it's showing first, and refuses if they differ.
* **Nothing is fetched.** Remote images stay off unless you set `MDW_IMG_REMOTE=1`.

## Images

An image on its own line, `![alt](picture.png)`, is drawn in the page in Ghostty, kitty, and Rex. Local PNG files need nothing else. On pages with images, dragging over text copies it. Other features use tools you may already have:

* JPEG, HEIC, and GIF: Python 3, plus `sips` (included with macOS) or ImageMagick
* SVG: Python 3 and `rsvg-convert`
* Mermaid diagrams: Python 3 and [`mmdc`](https://github.com/mermaid-js/mermaid-cli)

The `l` key also uses Python 3. Without these tools, the rest of mdw still works.

## Settings

Settings are environment variables.

| Variable | Effect |
| --- | --- |
| `MDW_THEME` | `light` or `dark`. By default mdw guesses from the name of your Ghostty theme, then uses the system setting. Set this if the guess is wrong |
| `MDW_PALETTE` | Path to a color file like [examples/palette.json](examples/palette.json). Every color in that file is required. By default mdw looks for `~/.config/mdw/palette.json` |
| `MDW_MAX_COLS` | Widest text column, 88 by default |
| `MDW_COLS`, `MDW_MARGIN` | Exact text width, and space to leave on the right, which is taken out of that width |
| `MDW_SCROLL_STEP` | Rows per `j`, `k`, or arrow press, 1.5 by default |
| `MDW_FOCUS=1`, `MDW_LIVE=1` | Start with the footer hidden, or following new text |
| `MDW_RESTORE=0` | Don't save or restore your position |
| `MDW_EDITOR`, `MDW_GUI_EDITOR` | Editors for `e` and `o` |
| `MDW_IMAGES` | `0` turns images off, `1` forces them on |
| `MDW_IMG_MEDIUM=d` | Send image data instead of file paths, for use over SSH |
| `MDW_IMG_MAX_ROWS` | Tallest an image can be, in rows |
| `MDW_CELL_PX` | Size of one character cell, such as `9x19`, if images look stretched |
| `MDW_IMG_REMOTE=1` | Allow remote images, downloaded with `curl` |
| `MDW_LINKS=0`, `MDW_EMOJI=0` | Turn off clickable links or `:emoji:` codes |
| `MDW_LINK_ROOT` | A folder to search when a linked file isn't found nearby |
| `MDW_FOLLOW=1` | Keep printing updates when piped, like `--follow` |
| `MDW_MAX_BYTES` | Read at most this many bytes of a file, 1 MiB by default and 128 MiB at most |

## Contributing

Bug reports and pull requests are welcome. To run the checks:

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
python3 -m venv .venv && .venv/bin/pip install pyte
.venv/bin/python -m unittest discover -s tests -p '*_test.py'
```

The Python tests run the real program in a simulated terminal with temporary files. They don't open windows or touch your settings.

## Upgrading from the shell version

Before version 2, mdw was a shell script that needed glow and fswatch. It's now a single Rust program that needs neither. `install.sh` replaces the old script, and you can delete `~/.local/lib/mdw` and `~/.local/share/mdw`. `MDW_GLOW_STYLE` no longer does anything, so use `MDW_PALETTE` for colors. The default text width is now 88 columns instead of 110.

## License

MIT. See [LICENSE](LICENSE).
