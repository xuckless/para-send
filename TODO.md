# TODO

Milestones in order. Decisions live in [AGENTS.md](AGENTS.md). Tick a box only when it is checked, not when it is written.

## M1: the engine and the command line · DONE

- [x] Identity: one certificate per install, kept private to the user
- [x] Discovery over mDNS; a name that belongs to a paired device can't be taken by another
- [x] Pairing with a six-digit code on both sides
- [x] Send files and folders; accept from paired devices, ask about strangers
- [x] Stream to disk, verify, resume after a cut, never overwrite
- [x] `para-send receive | list | pair | send | id`
- [x] Measured: receiver memory and speed on a large file
- [x] Two real computers, not two processes on one: a Mac and a Linux PC over Wi-Fi, 36 to 55 MB/s

## M2: the app, tray popover first · IN PROGRESS (owner, 2026-12-23: the app before the rest of the engine)

Engine, only what the popover needs:

- [x] Cancel from either side
- [x] The sender hears why it was refused: no space, a name not allowed here
- [x] Check free space before accepting
- [x] Text and links: sent on request, put on the clipboard when accepted (or paired)
- [x] Watch devices come and go, instead of looking for two seconds

The app:

- [x] App shell: tray, one instance, no Dock icon, engine events in, no window needed
- [x] The device object: idle, waiting, filling, done, failed
- [ ] Look at it dragged over and gone (hovered: done)
- [x] Drop on a device; paste, then pick a device; pick files. Tested through the real view and engine (`flows.rs`)
- [x] The same with a real drag on Linux, from GNOME's Files
- [ ] The same by hand, dragging from Finder, and on Windows
- [x] Answer requests and pairing codes in the popover, which never changes size
- [ ] System notifications, with Accept, Decline and Show on them: written; macOS refused them to the ad hoc signed test
      build, and then the popover opens instead
- [x] Global shortcut opens the popover
- [ ] Start at login: written, not tried
- [ ] The popover stays open while you go and fetch files
- [x] Measure every budget in AGENTS.md on macOS
- [ ] Linux: 128 MB where 60 is allowed, most of it graphics drivers
- [ ] Parallax: `Tray` says where its icon is without a click (its repo). Until then the shortcut opens the popover in the
      corner of the screen, unless the icon has been clicked before
- [x] The check draws itself as something lands, the warning as it fails: once, never looping
- [x] What LocalSend has: files, folder, text and paste as buttons, several devices one after another, look again, own
      name, who is accepted from, history on or off, light and dark, colour, language, keep running or not
- [ ] Have someone who speaks them read the Spanish, French, German and Portuguese
- [ ] Parallax: files dragged over the macOS tray icon as a `TrayEvent` (its repo, its rules)
- [x] Linux: run it there (GNOME on Wayland)
- [ ] Windows: run it there
- [ ] Windows and Linux: does the shortcut open the popover in the middle of a drag?
- [ ] Parallax: the tray says whether anything shows it (its repo). Until then `shell.rs` asks D-Bus on Linux

## M3: the rest of the engine

- [x] Limit simultaneous connections, and how often a stranger may ask
- [x] Keep the executable bit; allow names Windows refuses by renaming them
- [x] Unicode: names that differ only in normalisation on macOS
- [x] Clear out abandoned partial transfers after a week
- [x] Unpair
- [x] Add a device by address and remember it (VPN)
- [x] CI green on macOS, Windows and Linux
- [x] Try a device's addresses together instead of one after another
- [ ] IPv6

## M4: the window

- [x] Devices, history (show in folder), paired devices, settings
- [x] History: show, send again
- [x] The first start opens the window
- [x] Light and dark; keyboard only
- [ ] VoiceOver by ear
- [x] Icons: app, menu bar, tray, Windows, Linux

## M5: everyone else

- [x] `crates/localsend`: discovery, send and receive with LocalSend v2 devices, under the same permissions
- [ ] LocalSend on a phone, and one that wants a PIN
- [ ] Browser link and QR code for people without the app; marked as unencrypted
- [x] Install scripts for macOS, Linux and Windows; built, installed and started by CI
- [ ] Sign and notarize the Mac app; sign the Windows app
- [ ] Updater; until then, running the install script again

## Later

- [ ] Android, then iPhone (share sheet, long-running tasks, Bonjour)
- [ ] "Send to" in Finder, Explorer and the Linux file managers
- [ ] A shelf in the popover: collect things from several places, then send them together
- [ ] Send to several devices at once, reading each file once
- [ ] A watched folder that sends whatever lands in it
- [ ] Skip files the other side already has
- [ ] Compress only what shrinks, only when the network is the slow part
- [ ] Wake a paired computer that is asleep
