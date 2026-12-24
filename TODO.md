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

## M2: the app, tray popover first · IN PROGRESS (owner, 2026-12-23: the app before the rest of the engine)

Engine, only what the popover needs:

- [x] Cancel from either side
- [x] The sender hears why it was refused: no space, a name not allowed here
- [x] Check free space before accepting
- [x] Text and links: sent on request, put on the clipboard when accepted (or paired)
- [x] Watch devices come and go, instead of looking for two seconds

The app:

- [x] App shell: tray, one instance, no Dock icon, engine events in, no window needed
- [ ] The device object. Seen: idle, waiting, filling, done. Not yet looked at: hovered, dragged over, failed, gone
- [ ] Drop on a device; paste, then pick a device: written, never yet tried by hand
- [x] Answer requests and pairing codes in the popover, which never changes size
- [ ] A system notification when it is closed: written; macOS refused it to the ad hoc signed test build
- [x] Global shortcut opens the popover
- [ ] Start at login: written, not tried
- [ ] The popover stays open while you go and fetch files
- [ ] Measure every budget in AGENTS.md on macOS. Left: frames drawn at rest, CPU while a transfer animates, 100 transfers
- [ ] Parallax: `Tray` says where its icon is without a click (its repo). Until then the shortcut opens the popover in the
      corner of the screen, unless the icon has been clicked before
- [ ] Parallax: files dragged over the macOS tray icon as a `TrayEvent` (its repo, its rules)
- [ ] Windows and Linux: run it there; does the shortcut open the popover in the middle of a drag?

## M3: the rest of the engine

- [ ] Limit simultaneous connections, and how often a stranger may ask
- [ ] Keep the executable bit; allow names Windows refuses by renaming them, and say so
- [ ] Unicode: names that differ only in normalisation on macOS
- [ ] Clear out abandoned partial transfers after a week
- [x] Unpair
- [ ] Add a device by address and remember it (VPN)
- [ ] CI on macOS, Windows and Linux (the Windows name rules in `entries.rs` have never been compiled there)
- [ ] IPv6, and trying a device's addresses together instead of one after another

## M4: the window

- [x] Devices, history (show in folder), paired devices, settings
- [ ] History: open, send again
- [ ] Something to see the first time it is started
- [ ] Light, keyboard only, VoiceOver, reduced motion (dark and the accessibility tree have been looked at)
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
