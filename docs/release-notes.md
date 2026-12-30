The first release. Send files, text and links between your computers over your own network, and to anything that has
LocalSend.

**macOS and Linux**

```sh
curl -fsSL https://github.com/xuckless/para-send/releases/latest/download/install.sh | sh
```

**Windows**, in PowerShell

```powershell
irm https://github.com/xuckless/para-send/releases/latest/download/install.ps1 | iex
```

Both install the app and the `para-send` command for you only, check what they downloaded, and update when run again.
Use them rather than your browser: nothing is signed yet, and macOS stops an unsigned app that a browser downloaded.

Needs macOS 12, Windows 10, or a Linux from 2022 or later (glibc 2.35), on x86-64; Macs and Linux also on ARM.

**Known limits**

- Windows: the app builds, passes its tests and starts, but nobody has used it there day to day.
- Linux: it takes about 128 MB, twice what it should. GNOME shows its tray icon only with the AppIndicator extension.
- LocalSend on a phone should work, and hasn't been tried.
