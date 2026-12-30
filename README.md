<img src="crates/app/assets/icon.png" width="96" alt="">

# Para Send

Send files, text and links between your own computers, over your own network. No account, no server, nothing in the
cloud. Written in Rust, drawn with [Parallax](https://github.com/xuckless/parallax).

It lives in the menu bar or the tray. Click it, drop a file on the computer you want, and that computer fills up as the
file arrives.

![The popover: two computers nearby, a question, and a file that has arrived](docs/popover.png)

- **Light.** 15 to 30 MB at rest, and it draws nothing until something happens.
- **Pair once.** Compare six digits on both screens; after that, your computers accept from each other without asking.
  Strangers have to ask, unless you say otherwise.
- **Careful.** Encrypted on the way, every file verified, nothing overwritten, and a transfer that was cut off carries on
  where it stopped.
- **Not only files.** Write or paste text, a link or a picture, and pick a computer. Text goes to its clipboard.
- **Yours.** Light or dark, your colour, your name for the computer, in English, Spanish, French, German or Portuguese.
- **Talks to LocalSend.** Phones and computers that have LocalSend show up beside the others, and see yours.
- **Over a VPN too.** Add a computer by its address in Settings.

Open it from anywhere with <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>S</kbd> (<kbd>⌃⌥S</kbd> on a Mac).

## Install

**macOS and Linux**

```sh
curl -fsSL https://github.com/xuckless/para-send/releases/latest/download/install.sh | sh
```

**Windows**, in PowerShell

```powershell
irm https://github.com/xuckless/para-send/releases/latest/download/install.ps1 | iex
```

You get the app and the `para-send` command, for you only. Run it again to update. To take it away, end the first with
`| sh -s -- --uninstall`, or set `$env:PARA_SEND_UNINSTALL = '1'` before the second. The files are also on the
[releases page](https://github.com/xuckless/para-send/releases); nothing is signed yet, so macOS stops an app that a
browser downloaded.

## State

Built, used and measured on macOS, and tried on Linux with GNOME. The Windows version starts,
but nobody has used it day to day: expect rough edges.

## Build

You need Rust; [rust-toolchain.toml](rust-toolchain.toml) picks the version.

**macOS**

```sh
cargo install cargo-parallax
cd crates/app && cargo parallax build macos --release
```

**Linux**

```sh
# Debian and Ubuntu; other systems have the same libraries under other names
sudo apt install build-essential cmake pkg-config libfontconfig-dev libfreetype-dev libwayland-dev \
  libx11-xcb-dev libxkbcommon-x11-dev libdbus-1-dev
PARA_SEND_ARCHIVE=$(scripts/package.sh | tail -1) ./install.sh
```

GNOME shows tray icons only with the AppIndicator extension. Without one, Para Send opens its window when it starts;
open it again from the app menu.

**Windows**

```sh
cargo build --release -p para-send-app
```

**Only the command line**, anywhere: `cargo install --path crates/cli`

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
