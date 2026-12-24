# Para Send

Send files, text and links between your own computers, over your own network. No account, no server, nothing in the
cloud. Written in Rust, drawn with [Parallax](https://github.com/xuckless/parallax).

It lives in the menu bar or the tray. Click it, drop a file on the computer you want, and that computer fills up as the
file arrives.

- **Light.** 15 to 30 MB at rest, and it draws nothing until something happens.
- **Pair once.** Compare six digits on both screens; after that, your computers accept from each other without asking.
  Strangers always have to ask.
- **Careful.** Encrypted on the way, every file verified, nothing overwritten, and a transfer that was cut off carries on
  where it stopped.
- **Not only files.** Copy text or a link, press <kbd>⌘V</kbd> or <kbd>Ctrl</kbd>+<kbd>V</kbd>, pick a computer, and it
  is on that computer's clipboard.
- **Over a VPN too.** Add a computer by its address in Settings.

Open it from anywhere with <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>S</kbd> (<kbd>⌃⌥S</kbd> on a Mac).

## State

Built and measured on macOS. The Windows and Linux builds have not been run yet, and there is no installer.

## Build

You need the Rust version in [rust-toolchain.toml](rust-toolchain.toml), and for the app
`cargo install cargo-parallax`.

```sh
cd crates/app && cargo parallax build macos --release   # the app
cargo install --path crates/cli                         # the command line
```

## Command line

```sh
para-send receive --to ~/Downloads
para-send list
para-send pair studio
para-send send studio holiday.mov photos/
para-send text studio "https://example.com"
```

A device is its name, the start of its id, or its address.

## Working on it

[AGENTS.md](AGENTS.md) has the decisions and the rules, [TODO.md](TODO.md) what is next. Apache-2.0.
