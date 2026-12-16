# Welcome to mdw

A live Markdown reader for the terminal. Press `?` to find any command, `t` to jump to a section, or `F` to hide the footer.

## Try it here

- [ ] Press `x` and Enter to check off this line. It changes one character in the file.
- [ ] Search for `ridge` with `/` and jump with `n`.
- [ ] Press `e` to edit, then save and return.

> When text changes above you, the paragraph you're reading stays put.

## Montserrat Loop

The first train lets us off below the monastery. By the time we reach the ridge, the bells sound a long way away.

| Segment | Distance | Time |
|:--------|---------:|-----:|
| Monastery to Sant Joan | 2.1 km | 0:55 |
| Sant Joan to Sant Jeroni | 3.4 km | 1:10 |
| Ridge return | 5.6 km | 1:35 |
| **Total** | **11.1 km** | **3:40** |

### Along the way

1. Walk up to the funicular station.
2. Follow the path toward Sant Jeroni.
3. Stop for lunch above the valley.

*Sample trail notes for trying the reader.*

## A little Rust

```rust
fn distance(legs: &[f64]) -> f64 {
    legs.iter().sum()
}

let route = [2.1, 3.4, 5.6];
println!("{:.1} km", distance(&route));
```

## In color

In Ghostty, kitty, or Rex, press `z` to zoom. Use `+` and `-` to change the scale, the arrow keys to pan, and Esc to return.

![Rosé Pine palette](rose-pine-palette.png)

## While you write

Press `w` to follow new text as it arrives. Scroll up to pause. Press `G` to catch up.

Use `c` to copy a section, or `l` to open the [longer sample](showcase.md) in a split.
