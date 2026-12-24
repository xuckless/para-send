# TODO

Milestones in order. Decisions live in [AGENTS.md](AGENTS.md). Tick a box only when it is checked, not when it is written.

## M1: the engine and the command line · BUILT, one check left

- [x] Identity: one certificate per install, kept private to the user
- [x] Discovery over mDNS; a name that belongs to a paired device can't be taken by another
- [x] Pairing with a six-digit code on both sides
- [x] Send files and folders; accept from paired devices, ask about strangers
- [x] Stream to disk, verify, resume after a cut, never overwrite
- [x] `para-send receive | list | pair | send | id`
- [x] Measured: receiver memory and speed on a large file
- [ ] Two real computers, not two processes on one


## M2: the engine a UI can stand on

- [ ] Transfer state as one enum with a transition table: waiting, sending, cancelling, done, failed
- [ ] Cancel from either side, and stop listening cleanly
- [ ] The receiver tells the sender why it failed (disk full, name not allowed) instead of hanging up
- [ ] Check free space before accepting
- [ ] Limit simultaneous connections, and how often a stranger may ask
- [ ] Text, links and images: sent on request, put on the clipboard only when the receiver says so (or is paired)
- [ ] Keep the executable bit; allow names Windows refuses by renaming them, and say so
- [ ] Unicode: names that differ only in normalisation on macOS
- [ ] Clear out abandoned partial transfers after a week
- [ ] Unpair; add a device by address and remember it (VPN)
- [ ] CI on macOS, Windows and Linux (the Windows name rules in `entries.rs` have never been compiled there)
- [ ] IPv6, and trying a device's addresses together instead of one after another

## M3: the tray popover

- [ ] Parallax: files dragged over the macOS tray icon as a `TrayEvent` (its repo, its rules)
- [ ] Spike on real Windows and Linux: does the global shortcut open the popover in the middle of a drag?
- [ ] App shell: tray, one instance, start at login, engine events in, no window needed
- [ ] Design the device object first, with every state: idle, hovered, asking, filling, done, failed, gone
- [ ] Drop on a device; paste, then pick a device
- [ ] Answer requests and pairing codes in the popover; a system notification when it is closed
- [ ] Measure every budget in AGENTS.md, on each OS

## M4: the window

- [ ] Devices, history (open, show in folder, send again), paired devices, settings
- [ ] Light and dark, keyboard, screen reader, reduced motion
- [ ] Icon and brand

## M5: everyone else

- [ ] `crates/localsend`: discovery, send and receive with LocalSend v2 devices, always asking
- [ ] Browser link and QR code for people without the app; marked as unencrypted
- [ ] First release: installers, signing, updater, README

## Later

- [ ] Android, then iPhone (share sheet, long-running tasks, Bonjour)
- [ ] "Send to" in Finder, Explorer and the Linux file managers
- [ ] A shelf in the popover: collect things from several places, then send them together
- [ ] Send to several devices at once, reading each file once
- [ ] A watched folder that sends whatever lands in it
- [ ] Skip files the other side already has
- [ ] Compress only what shrinks, only when the network is the slow part
- [ ] Wake a paired computer that is asleep
