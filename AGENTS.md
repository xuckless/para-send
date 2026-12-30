# AGENTS.md

For anyone, agent or human, changing this repo. What to do next is in [TODO.md](TODO.md).

**Para Send moves files, text and links between your computers over the local network.** Rust all the way: an engine
with no UI, a command line tool, and a desktop app drawn with [Parallax](https://github.com/xuckless/parallax).
No servers, no accounts.

It exists because LocalSend is heavy. Measured on the owner's Mac on 2026-12-23 (v1.17.0, idle, up for 6 days):
323 MB footprint, 214 MB of it graphics memory, and about 0.75 % CPU doing nothing. The owner has seen 1 GB, and 20 %
CPU while it animates.

## Core tenets

1. **Light is the feature.** The [budgets](#budgets) are requirements. A change that breaks one is a bug.
2. **You should rarely need the main window.** Dropping or pasting into the tray popover is the main path, on every OS.
3. **PC first.** macOS, Windows and Linux are the release. Phones come later and must not shape the desktop.
4. **Caveman Code.** Behaviour is data, state is one enum, then the simplest thing that works. The skill is in
   `.claude/skills/caveman-code`; read it before writing code.
5. **Never lose or damage a file.** Nothing is overwritten, nothing half-received is shown as received, every file is
   verified.
6. **Trust is a key, never a name.** Names and discovery packets are claims anyone can make.
7. **Errors are typed and say what to do next.** No `unwrap`, `panic!` or `todo!` outside tests.

## Working rules (owner)

- **No AI attribution** in commits, PRs, issues, releases or any message, and no session links anywhere.
- One concern per commit, imperative subject. **Everything goes straight to `main`, with no pull requests** (owner,
  2026-12-30). Publishing and releasing wait for the owner.
- Commit as `xuckless <xuckless@users.noreply.github.com>`.
- Parallax fixes go to the Parallax repo under its own `AGENTS.md`, never as a fork or a workaround here.
- Before finishing: `cargo fmt --all`, `cargo clippy --workspace --all-targets`, `cargo test --workspace`.

## Budgets

| What | Limit |
|---|---|
| App at rest, window and popover closed | 60 MB, 0 frames drawn, under 0.1 % CPU |
| App with a window open, at rest | 80 MB, 0 frames drawn |
| App while a transfer animates | under 5 % of one core for the UI |
| `para-send receive`, any file size | 10 MB (measured 3.4 MB, see below) |
| Repeating 100 transfers | memory returns to within 5 MB of where it started |
| Transfer speed | limited by the network or the disk, not by us |

Memory is the OS's physical footprint (`footprint <pid>` on macOS, PSS on Linux, private working set on Windows), of a
release build. The owner has seen 40 to 50 MB for a Parallax app on this Mac, which is where 60 comes from.

Engine, measured 2026-12-23 on the owner's Mac, two processes over loopback: the receiver took 1.9 MB when idle, 2.7 MB
at most during a 2 GB file at 753 MB/s, 3.4 MB after 110 transfers, and 0.01 s of CPU in 15 s idle.

App, measured on the same Mac, release build, 2026-12-29 with Parallax 0.11.2: 15 MB before the popover is first opened
and still after 40 transfers, 34 to 37 MB with it open, 27 MB with it closed again and after 100 transfers (3.2 GB, 10,000
small files). Measured 2026-12-23 with 0.10: 42 MB with the window open. Receiving 8 files of
629 MB costs the UI thread 1.9 % of a core, and at rest it does nothing at all, open or closed. `leaks` finds 272
bytes.

App on Linux, measured 2026-12-29 (GNOME on Wayland, NVIDIA driver, release build): 0 % CPU with the window closed and 0
frames with it open, but 128 MB PSS either way, **over budget**. Most of it is the graphics drivers, of which Mesa's software one
(with LLVM) is loaded without being used. Not yet looked into.

One buffer serves a whole transfer. One for each file left 8 MB of holes behind in the allocator.

## Layout

| Crate | Owns | Status |
|---|---|---|
| `crates/core` (`para-send-core`) | identity, discovery, pairing, trust, transfers | here |
| `crates/cli` (`para-send`) | the command line | here |
| `crates/app` | the Parallax app: tray, popover, window | here; run on macOS and Linux |
| `crates/icons` | draws every icon file from the SVGs in `crates/app/assets`: `cargo run -p para-send-icons` | here |
| `crates/localsend` | talking to LocalSend devices | here |

Dependencies point one way: `cli` and `app` depend on `localsend` and `core`, `localsend` on `core`; `core` depends on none
of them and knows no UI.

## Releasing

Only when the owner says so. As Skink does it: files on GitHub, and one install script for each kind of system.

1. Set the version in `Cargo.toml` and write `docs/release-notes.md`.
2. If the packaging changed, start `release.yml` by hand first: it tests, builds for every OS, installs with the real
   scripts and starts the app, and publishes nothing.
3. Push the tag `v<version>`. That does the same, publishes, then installs it everywhere with the public commands.

**CI runs only for a release** (owner, 2026-12-29): never on a pull request or a push to a branch. Builds that don't need
each other run side by side, each kind of Mac on its own.

Nothing is signed yet. What the scripts download opens anyway; an archive downloaded with a browser is stopped by macOS.

## Architecture decisions

Settled. Only the owner reopens one.

- **Threads, not an async runtime.** A PC talks to a handful of devices at once. One blocking thread per connection is
  the state machine, written as straight-line code, and costs nothing at rest.
- **TCP with TLS 1.3, not QUIC.** Studies of fast networks find QUIC slower and heavier on the CPU than TCP with TLS,
  and a LAN gives QUIC little to win back. Reopen only with our own numbers.
- **Discovery is mDNS** (`_parasend._tcp`). It needs no custom multicast, which matters on iPhones later, where Apple
  gates that behind an entitlement. Across a VPN, a device is added by address.
- **A device is its certificate.** One self-signed P-256 certificate per install; the device's id is its SHA-256. This
  is also LocalSend's fingerprint, so one identity serves both.
- **Our own protocol first, LocalSend as a separate crate.** Its limits never leak into ours. A device that has both is
  shown once and reached by ours.
- **Permissions hold for LocalSend devices too** (owner, 2026-12-29). LocalSend has no code to compare, so "Always
  accept" stands where "Pair" does: it goes one way, and trusts the key the device proved to hold at that moment.

### The protocol (version 1)

One connection carries one request, over mutual TLS with ALPN `parasend/1`. The two sides take turns; there is no
multiplexing. Control messages are a 4-byte big-endian length and JSON; file contents are raw.

1. Both send `Hello` (name, OS).
2. The caller sends `Pair`, `Text`, or `Send` (the list of folders and files).
3. **Send:** the receiver answers `Declined`, `Refused` with why (no space, a name not allowed there), or `Accepted` with how much of each file it already has. The caller streams
   the rest of each file followed by the BLAKE3 hash of the *whole* file. The receiver answers `Finished` with the files
   that did not match, if any.
4. **Pair:** a commitment, then two nonces, then both people compare a six-digit code. The commitment is what stops
   someone in the middle from searching for keys that give a matching code. Don't remove it to save a round trip.

### LocalSend (its protocol, version 2)

- Announcements go to 224.0.0.167:53317 as this appears, then once a minute. A device that says nothing for 150 s is
  forgotten. The answer to one is an HTTPS request, never UDP: LocalSend 1.19 no longer listens for that.
- The server takes port 53317 when it is free and any other when a LocalSend has it, so both can run on one computer.
- **What is on this computer is never shown to it,** and it can't send to itself, by either protocol.
- Announcements are heard on the group's own address, as an older LocalSend on a Mac keeps the port for every other one.
- Its files carry no whole-file hash unless the sender gives one, and nothing resumes. Empty folders can't be sent.
- Checked 2026-12-29 between a Mac and a Linux PC with LocalSend's own 1.19.2 command line: files, folders and text both ways, declined,
  accepted, always accepted.

### Receiving

Everything lands in `<destination>/.para-send/<transfer key>/` and moves out only when the whole transfer is verified.
The key is the sender's id and the exact file list, so sending the same thing again resumes it. An existing name gets
` (2)`; nothing is replaced.

The destination itself is never made anew, as it may be on a drive that isn't plugged in. A transfer nobody came back to
for a week is cleared out. A question is taken down when the other side stops waiting.

Paths from the network are hostile: `entries.rs` is the only place that turns them into paths, and it checks them first. A name that would lead
out of its folder is refused; one this OS can't write is changed (`Rules`, one row per OS, all tested everywhere).

### Who may do what

| Peer | Pair | Send |
|---|---|---|
| Paired | ask | accept |
| Stranger | ask | ask |

The person can change the second column (`Accepts`): ask about everyone, or take files from everyone. Text from a stranger
is always asked about, as the clipboard is what gets pasted next.

A stranger can ask one question at a time, and after two times "no" has to be quiet for a minute (`limits.rs`, by
address, as anyone can make a new device id for every try). That also bounds the connections one address may hold.

Pairing always asks both people. Sending is decided in `Receiver::receive`.

## The app

**Position: the devices are the interface.** Each nearby computer is drawn as itself (laptop, desktop, tower). You drop
onto the device, it fills as the bytes land, and it holds the finished thing for a moment. Target, progress and result
are one object. No radar, no floating bubbles, no list of rows with a progress bar beside each.

- **Motion:** it moves only when something happens. No looping animation, ever, including "searching". Progress is
  redrawn when it changes visibly, at most 30 times a second.
- **Popover:** opens at the tray icon, already focused, showing the devices and nothing else you have to get past. Drop
  files on a device, or paste and pick a device. Arriving requests are answered here too. Escape closes it.
- **Nothing moves when you press something.** The popover has one size. Under the devices is one place, the desk, and
  only what is in it changes: how to begin, what is in hand, a question.
- **The window** is for history, paired devices and settings. It shows the same devices view. The app is in the Dock only
  while it is open. Starting the app again opens it.
- **It looks like the OS it is on:** `theme.rs` picks a look for each, with the person's accent colour, and `skin` cuts
  the widgets to ours. Restyle a widget there, never where it is used. The accent is for the one thing to press.
- **Words are in `locales/`,** one file per language, read with `t!`; the engine's errors get theirs in `words.rs`. A test
  holds every language to the same phrases.
- **What was said is not kept:** history has "Text" for a text that was sent, never its words.
- **Views raise actions, the shell acts.** Notifications link only through `cargo parallax`, so a view that calls the shell
  breaks `cargo test` on a Mac.
- **Letters need room:** a widget label with less than 1.4 of line height cuts the feet off g and y. Set it in `skin`.
- **Everything works by keyboard and screen reader,** and with reduced motion.
- Use Parallax by its skill (`https://parallaxrs.dev/skill.md`): depend on `parallax` 0.11 and its plugins only, build
  with `cargo parallax`, take every colour and size from the theme.

### What each OS allows

| | Drop on the tray icon | How dropping works |
|---|---|---|
| macOS | possible, but Parallax's tray plugin doesn't offer it yet | hover the icon with files and the popover opens; drop there |
| Windows | the notification area takes no drops | click the icon, or press the shortcut mid-drag; the popover stays open |
| Linux | StatusNotifier icons take no drops; GNOME needs an extension to show them at all | as on Windows; the shortcut is the way in when there is no tray |

The popover must not close when it loses focus to the file manager you are about to drag from.
