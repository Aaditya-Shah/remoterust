<div align="center">

<img src="assets/icon/remoterust-256.png" width="112" alt="RemoteRust logo">

# RemoteRust

**Remote desktop (RDP), SSH, file transfer and keyboard-and-mouse sharing for every device you own, in one fast app written in Rust.**

A free, open alternative to AnyDesk, TeamViewer, Remote Desktop Manager and Barrier for your own PCs, servers and Raspberry Pis.

[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-dea584?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS%20%7C%20Android-6c5ce7)](#download)
[![License](https://img.shields.io/badge/license-MIT%20or%20Apache--2.0-blue)](#license)
[![Price](https://img.shields.io/badge/every%20feature-free-2ecc71)](#features)

[Download](#download) · [Features](#features) · [Screenshots](#screenshots) · [FAQ](#faq) · [Release notes](#release-notes)

<img src="docs/media/preview.gif" width="720" alt="RemoteRust launch preview: device cards, SSH terminal, remote desktop and connect by ID">

</div>

## What is RemoteRust?

RemoteRust is a desktop app for reaching your own computers. Every device (Windows PC, Linux server, Mac, Raspberry Pi) is a card you click to open a **remote desktop (RDP)**, an **SSH terminal**, **SFTP file transfer** or **port forwarding**. It can also **share this PC** with any Remote Desktop app, **connect by ID** like AnyDesk (on the same Wi-Fi, a phone hotspot, or any network through your own free Cloudflare relay), and **share one keyboard and mouse across two PCs** like Barrier or Synergy.

It's written in Rust, so it starts fast, stays light on memory and has no runtime to install. Passwords and keys live in an encrypted vault (Argon2id and XChaCha20-Poly1305). There's no account, no subscription and no tracking.

## Download

Get the latest files from the [Releases page](../../releases/latest).

| System | File | Notes |
|---|---|---|
| Windows 10/11 (x64) | `RemoteRust-<version>-windows-x64.zip` | Unzip and run `RemoteRust.exe` |
| Linux x64 | `RemoteRust-<version>-linux-x64.tar.gz` | Ubuntu 20.04+, Debian 11+, Fedora, Arch, Kali |
| Linux arm64 / Raspberry Pi 4 and 5 | `RemoteRust-<version>-linux-arm64.tar.gz` | 64-bit Raspberry Pi OS and other ARM boards |
| macOS 11+ (Intel and Apple silicon) | `RemoteRust-<version>-macos.dmg` | Built by GitHub Actions; right-click > Open the first time |
| Android 8+ | `RemoteRust-<version>-android.apk` | Built by GitHub Actions; phone layout |
| iPhone and iPad | Use Microsoft's Windows App | Connects to a PC shared with RemoteRust |

## Features

| | What you get |
|---|---|
| **Device library** | Every device as a card with a live preview, online status, ping, Tailscale link check (direct or relayed), groups, tags, favourites and search (Ctrl+K) |
| **Remote desktop (RDP)** | Windows and Linux (xrdp), secure sign-in (NLA) with fallback, full screen, clipboard, system keys (Windows key, Alt+Tab) sent to the remote PC, speed presets, auto-reconnect |
| **SSH terminal** | Tabs, full colours, scrollback, copy on select, snippets, type in all tabs at once, host-key checks, **auto sudo** (types your saved sudo password when asked) |
| **Files (SFTP)** | Browse, upload and download files and whole folders with drag and drop, progress and cancel |
| **Port forwarding** | Local tunnels and a SOCKS proxy through any SSH device |
| **SSH keys** | Make Ed25519 keys and put them on a device in one click |
| **Share this PC** | A standard RDP server: Windows Remote Desktop, the Windows App on phones and Macs, or RemoteRust can connect. Access code, Allow or Deny prompt, a sign on screen while someone is connected, chat, view only |
| **Connect by ID** | Like AnyDesk: find PCs on the same Wi-Fi or hotspot with no setup, or reach them from any network through your own free Cloudflare relay (one click: **Sign in with Cloudflare**) |
| **Keyboard & mouse** | Like Barrier or Synergy: move the mouse off the edge of one screen and it carries on on the other PC, with keys and copy and paste. Encrypted, with Scroll Lock to come back |
| **Tailscale** | Lists your tailnet and adds devices in a click |
| **Vault** | Every secret encrypted; unlock with Windows sign-in or a master password |

## Why Rust?

- **Fast and light:** a single native binary, no Electron, no .NET or Java runtime. It opens in a moment and uses little memory.
- **Safe by design:** Rust's memory safety, with well-known crates doing the heavy lifting: [IronRDP](https://github.com/Devolutions/IronRDP) for remote desktop, [russh](https://github.com/Eugeny/russh) for SSH and SFTP, [egui](https://github.com/emilk/egui) for the interface.
- **One codebase everywhere:** the same code runs on Windows, Linux, macOS and Android.

## Use RemoteRust instead of…

- **AnyDesk or TeamViewer** for your own devices: connect by ID on the same Wi-Fi or through a relay you own, with every feature free.
- **Remote Desktop Manager, mRemoteNG or Remmina:** one app for RDP, SSH, SFTP and tunnels, with saved devices and an encrypted vault.
- **Barrier, Synergy or Input Leap:** one keyboard and mouse across two PCs, built in.
- **PuTTY plus WinSCP:** SSH and file transfer in the same window.

## Screenshots

All screenshots and videos use made-up devices and addresses.

| | |
|---|---|
| ![Devices](docs/screenshots/devices.png) | ![Remote desktop](docs/screenshots/rdp.png) |
| ![SSH terminal with auto sudo](docs/screenshots/terminal.png) | ![Files over SFTP](docs/screenshots/files.png) |
| ![Share this PC](docs/screenshots/share.png) | ![Connect by ID](docs/screenshots/connect-id.png) |
| ![Keyboard and mouse sharing](docs/screenshots/kvm.png) | ![Phone layout](docs/screenshots/phone.png) |

Watch the [30-second launch video](docs/media/RemoteRust-launch-30s.mp4). It is also attached to each release.

## Install and start

**Windows 10/11 (x64)**

1. Unzip `RemoteRust-<version>-windows-x64.zip` anywhere, for example `C:\Apps\RemoteRust`.
2. Run `RemoteRust.exe`.
   Windows may show "Windows protected your PC" because the app isn't code-signed yet. Click **More info**, then **Run anyway**.
3. Set up the vault. By default it unlocks automatically with your Windows account (DPAPI). You can also add a master password.

Want everything kept next to the exe (USB stick)? Create an empty file called `portable.txt` beside `RemoteRust.exe`; the app then keeps its data in a `data` folder there. Otherwise it uses `%APPDATA%\RemoteRust`.

**Linux (x64, or arm64 for Raspberry Pi 4/5 and other 64-bit ARM boards)**

1. Unpack: `tar -xzf RemoteRust-0.7.0-linux-x64.tar.gz` (or the `linux-arm64` one).
2. Run `./RemoteRust-0.7.0-linux-x64/install.sh`. It puts the app in `~/.local/bin`, adds it to your app menu and needs no root. Or just run `./remoterust` from the folder.
3. Works on Ubuntu 20.04 and newer, Debian 11 and newer, Raspberry Pi OS Bullseye and newer, Fedora, Arch and others with glibc 2.31 or newer, under X11 or Wayland. The vault lives in `~/.local/share/remoterust`. On Linux, "unlock automatically" keeps the key in a file only your account can read, so a master password is the stronger choice.

The first time it opens, RemoteRust plays its launch music with a 70-second animated demo: a cursor clicks through every screen (devices, Tailscale, a new device, the terminal with auto sudo, files, remote desktop, port forwarding, sharing, connect by ID). Press Esc or **Skip demo** to close it. Then a 6-step tour shows the main ideas. Both show once only; watch them again any time from **About** (**Watch the demo**, **Show the tour**). Set `RR_NO_MUSIC=1` to keep it silent. The same demo is in `RemoteRust-demo.mp4` (1080p) for sharing.

## Release notes

- **New in 0.7.0**
  - **Keyboard & mouse (like Barrier)**: use one keyboard and mouse on two PCs. On the PC you want to control, open **Keyboard & mouse** and press **Turn on**; it shows a code. On the PC with the keyboard and mouse, pick the other PC (it shows up on the same Wi-Fi) or type its address, type the code, choose which side its screen is on and press **Connect**. Move the mouse off that edge and it carries on on the other PC, keys included. Move back, or press **Scroll Lock**, to come back. Text you copy goes across both ways.
  - The PC being used shows a sign with **Disconnect** and **Turn off** while someone's keyboard and mouse are on it. Everything between the two PCs is encrypted with a key made from the code, a wrong code is refused, and five wrong codes block that address for ten minutes.
  - Works between Windows and Linux (X11) PCs, with any number of monitors on each (the whole desktop counts as one screen edge).
  - **Fixed: connecting to a PC that shares with RemoteRust.** When a remote desktop doesn't answer, RemoteRust now also tries the other usual port (3389 for Windows' own Remote Desktop, 3390 for RemoteRust's Share this PC) and saves the one that works. When nothing answers, it says whether the PC refused (it's there, but nothing is sharing) or didn't answer at all (usually a firewall), with the fix for each, including the exact firewall command for Linux and Windows.
  - **Fixed: a wrong user name or code showed a confusing message** ("server requires Enhanced RDP Security with CredSSP"). RemoteRust now says plainly that the sign-in was refused and what to check, and hides the library's file paths. A **Copy this message** button copies the whole message.
  - **Sign in with Cloudflare is now really one click**: it always opens your browser to Cloudflare's sign-in (before, if Cloudflare's tool was already signed in from an earlier manual setup, it skipped that), then makes your account's workers.dev name by itself if it has none (like `remoterust-k3x9q2`), puts the relay on your account, tests it and fills in the address. Each step shows with a tick as it finishes, and there's a Cancel button.
  - **Firewall check on the sharing PC**: on Linux, Share this PC and Keyboard & mouse warn when ufw or firewalld is on and show the command that lets other devices in (for example `sudo ufw allow 3390/tcp`). On Windows, a **Copy command** button gives the `netsh` command, for when the Windows Firewall question was missed. RemoteRust never changes the firewall itself.
- **New in 0.6.0**
  - **Connect by ID asks for everything in one place**: type their ID, user name and access code right in the dialog and press Connect. No trip to Settings.
  - **Same Wi-Fi or phone hotspot, no setup**: turn on **On the same Wi-Fi or phone hotspot** on Share this PC. Another RemoteRust on that network sees this PC under **Nearby** in Connect by ID, and connects straight to it. No internet, Cloudflare or Tailscale needed.
  - **Sign in with Cloudflare**: to connect from any network, press **Sign in with Cloudflare** (in Connect by ID or Settings). Your browser opens Cloudflare's sign-in; once you allow it, RemoteRust puts the relay on your account and saves its address by itself. It needs Node.js on that PC; if it's missing, RemoteRust says so and links to it. The manual steps are still there under **Set it up by hand instead**.
  - **What a relay is**, explained where you set it up: a small program on your own free Cloudflare account that passes the encrypted connection between two PCs on different networks.
  - **First run**: launch music with the demo, Skip button, then the 6-step tour, once only. About has **Watch the demo** and **Show the tour**.
  - **Fixed**: the LinkedIn and GitHub buttons on About now open your browser.
- **New in 0.5.0**
  - **Connect by ID (like AnyDesk)**: reach a PC from any network by a 9-digit ID, without Tailscale or opening ports. It goes through a small relay on **your own free Cloudflare account**, which you set up once (see "Set up connect by ID" below). The sharing PC turns on **Also let RemoteRust connect by ID** on Share this PC; the other person presses **Connect by ID** on the devices page and types the ID, user name and code. The person at the sharing PC still approves each guest. The relay only passes the connection along; it stays encrypted from one RemoteRust to the other.
  - **Cleaner screens**: Share this PC, Settings and About now use two balanced columns. Pop-ups (Allow or Deny and every other one) have even padding and a dark backdrop, checkboxes and radio buttons are easy to see, labels line up, and the Stop buttons use a proper power icon.
  - **Share this PC** gained **Copy invite** (a ready-to-paste message), a "Connect from" guide for Windows, phones and RemoteRust, recent connections, and a banner at the top while someone is connected so it never covers the page.
  - **First-run demo**: the old tour is now an animated product demo with a moving cursor, also saved as an MP4.
- **New in 0.4.0**
  - **System keys go to the remote desktop**: while a remote desktop tab has the keyboard, the Windows key, Alt+Tab, Ctrl+Esc, Alt+Esc and Alt+Space go to the remote computer instead of this PC (Windows). Switch it off in Settings > Remote desktop.
  - **Faster remote desktop**: the picture is now compressed (it wasn't before), and each device has a **Speed** choice: Best picture, Balanced (the default: no wallpaper or window animations) or Fastest (also fewer colours, for slow or relayed links).
  - **Device previews**: each card shows a picture of the remote desktop from your last session, or the last lines of the terminal for SSH devices, like AnyDesk's recent sessions. They're kept inside the encrypted vault; turn them off in Settings or clear one from the card's menu.
  - **Tailscale link check**: the card says **Direct** or **Relayed** for Tailscale devices. Relayed means Tailscale couldn't make a direct link and is sending everything through one of its relay servers, which adds a lot of delay. The response time is now the better of two tries, so a slow first connection doesn't show as the device's speed.
  - **Addresses cleaned**: pasting `http://100.83.17.201` or `pi.local:22` into an address field no longer breaks anything; RemoteRust keeps just the host.
  - **About page** with the story behind RemoteRust and links, a **first-run tour**, a new logo, and a Linux version.
- **Device library**: name, OS, group, tags, favourite, host/IP, Tailscale IP or name, SSH and RDP ports, user name, password, sudo password, root password, SSH key, notes. Search with Ctrl+K. Live online/offline dots with response time.
- **Tailscale**: if Tailscale is installed, the Tailscale page lists every machine on your tailnet and adds one in a click. When a device has both a LAN address and a Tailscale address, RemoteRust tries them in order and uses the one that answers.
- **SSH terminal** with tabs: full colours, scrollback, mouse selection with copy-on-select, right-click paste, bracketed paste, keep-alive, reconnect, host-key check with fingerprint (and a loud warning if a key changes).
- **Auto sudo** (per device, off unless you turn it on): when a command prints a `sudo` or `su` password prompt, RemoteRust types the saved password once. If the password is refused, it stops and lets you type. You can switch it per tab. Optional "open as root" runs `sudo -i` at login.
- **Snippets**: saved commands, sent to the terminal from the Snippets menu.
- **SSH keys**: make a new Ed25519 key in one click, import a private key (with passphrase), copy its public key, and **Put on a device**: RemoteRust signs in once with the saved password, adds the key to `~/.ssh/authorized_keys` (no duplicates, correct permissions) and can switch that device to the key.
- **Files (SFTP)**: open "Browse files" on any SSH device or press **Files** in a terminal tab. Back, up, type a path, filter, show hidden files, new folder, rename (F2), delete with a confirm (whole folders too), copy path. Download files or whole folders (double-click a file), upload with the button or by dragging files and folders onto the window. Transfers run side by side with progress, speed-friendly 256 KB chunks and a Cancel button; a download is written to a temporary `.rrpart` file and only renamed when complete, so a cancelled one never leaves a half file. Downloads go to your Downloads folder (change it in Settings).
- **Port forwarding**: open a service on a device as if it ran on this PC (for example Home Assistant, a router page, a database or VNC), or start a SOCKS proxy to browse through a device. Quick picks for common ports, switches to turn each tunnel on and off, live connection counts, one SSH connection per device shared by all its tunnels. Tunnels listen on 127.0.0.1 only.
- **Type in all**: in a terminal tab, switch on **Type in all** and what you type (and snippets you send) goes to every open SSH tab at once. The button turns amber while it's on.
- **Remote desktop** with tabs: Windows and Linux (xrdp). Fits the picture to the window or resizes the remote desktop to match it, full screen (Ctrl+Alt+Enter), clipboard text, remote cursor, Ctrl+Alt+Del button, auto-reconnect. Tries secure sign-in (NLA) first and falls back automatically for servers that don't support it, such as many xrdp setups.
- **Share this PC**: let another device use this PC with Windows Remote Desktop (mstsc), the Windows App / Remote Desktop app on a phone or Mac, or RemoteRust. It speaks standard RDP with secure sign-in (NLA). Open **Share this PC** in the sidebar and press **Start sharing**. Nothing listens until you do, and it stops when you press Stop or close RemoteRust.
  - The other device types the address shown (for example your Tailscale `100.x` address and port **3390**), the user name (`remoterust` unless you change it) and the access code. **New code** makes a fresh one at any time.
  - **Who may connect**: your Tailscale devices only (the default), Tailscale and your home network, only this PC (for trying it out), or anyone who can reach this PC.
  - **Ask me each time** (on by default): when someone signs in with the right code, RemoteRust comes to the front and asks Allow or Deny. No answer in 25 seconds means Deny.
  - While someone is connected, a sign stays at the top of the screen with who it is, how long they've been on, **Disconnect**, **Stop**, **View only / Allow control** and **Chat**.
  - **Chat**: a chat box on this PC's screen. The person connected sees it in their remote desktop picture and can type in it; you type in the same box. (Windows Remote Desktop and the phone app have no chat feature of their own, so this is how it works with them.)
  - After 5 wrong codes from one address, that address is refused for 10 minutes.
- **Vault**: every password and key is encrypted (XChaCha20-Poly1305, key from Argon2id and/or Windows DPAPI). Nothing is stored in plain text.
- Dark and light theme, adjustable interface and terminal size.

## Connecting to this PC from another device

1. On this PC: **Share this PC**, then **Start sharing**. The first time, Windows Firewall asks whether RemoteRust may accept connections; allow it on private networks.
2. On a Windows PC: open Remote Desktop Connection (`mstsc`), type the address with the port, for example `100.101.42.18:3390`, and connect. When it asks for a password, choose **More choices > Use a different account**, type the user name and the access code.
3. On a phone, tablet or Mac: install Microsoft's **Windows App** (it was called Remote Desktop), add a PC with the same address and port, and use the user name and access code when it asks.
4. The first time, the other device warns that it can't verify this PC's certificate. That's expected for a PC's own certificate. Check that the thumbprint it shows matches the one on the Share this PC page, then continue.
5. Over Tailscale both devices must be signed in to your tailnet. Port 3389 is Windows' own Remote Desktop, so RemoteRust uses 3390.

## Connect by ID: same Wi-Fi, hotspot or any network

**Same Wi-Fi or phone hotspot** (nothing to set up): on the sharing PC, turn on **On the same Wi-Fi or phone hotspot** on Share this PC and start sharing. On the other PC, press **Connect by ID**: the sharing PC appears under Nearby. Tap it (or type its ID), type the user name and code, and press Connect. It connects directly over the local network.

**Any network** (needs a relay, set up once, free): a relay is a small program on your own Cloudflare account that both PCs can reach, so they can find each other from different networks without Tailscale or opening ports. RemoteRust doesn't run one for you, so your connections never go through anyone else's server.

1. Install Node.js (nodejs.org) if you don't have it.
2. Press **Sign in with Cloudflare** (in Connect by ID or Settings). Sign in or make a free account in the browser window and allow access. RemoteRust then puts the relay on your account and saves its address.
3. On the other PC, paste the same relay address into Settings (or sign in there with the same Cloudflare account).

If your account has no `workers.dev` name yet, RemoteRust makes one for you. Only if Cloudflare refuses does it show a **Pick a name** button that opens the exact Cloudflare page. To do it by hand instead: open a terminal in the `relay` folder (Settings > **Open the relay folder**), run `npx wrangler login`, then `npx wrangler deploy`, and paste the `workers.dev` address it prints into Settings on both PCs.

Good to know: the free plan has daily limits that suit personal use. A connection through Cloudflare adds some delay compared with a direct link, so same Wi-Fi or Tailscale is faster when you have it. The ID is claimed by the first PC that uses it; **New ID** on Share this PC makes another. Only RemoteRust can connect by ID (Windows Remote Desktop and the phone apps connect by address).

## Tips for your Linux boxes (xrdp)

- xrdp listens on port **3389** unless you changed it. Put the port you actually use in the device's Remote desktop tab.
- If the desktop is black or closes right away, the Linux side usually has no desktop session set up for xrdp. On Ubuntu/Debian/Raspberry Pi OS: `sudo apt install xrdp xorgxrdp`, then put your desktop's start command in `~/.xsession` (for example `echo "startxfce4" > ~/.xsession`), and log out of the local desktop for that user.
- Over Tailscale, use the device's 100.x address or its Tailscale name.

## Keyboard

- Ctrl+K: search devices
- Ctrl+Alt+Enter: full screen in a remote desktop tab
- In the terminal, Ctrl+C with text selected copies it; with nothing selected it sends ^C as usual. Ctrl+V or right-click pastes.

## Honest limits in 0.7.0

- Ctrl+Alt+Del and Windows+L always stay with this PC (Windows doesn't let any app take them). Use the Ctrl+Alt+Del button in the remote desktop bar. On Linux, system keys such as Super are still handled by your desktop first.
- If a device shows **Relayed**, the delay comes from the Tailscale path, not from RemoteRust. Choosing **Fastest** helps; a direct Tailscale link helps most.
- Sound, drive sharing and printers aren't passed through RDP yet.
- Port forwarding covers "this PC to the device" and SOCKS (no user name/password, CONNECT only). Reverse forwarding (device to this PC) isn't in yet.
- New keys are Ed25519, which every current OpenSSH accepts. Very old devices that need RSA can still use an imported RSA key.
- Sharing this PC: one person at a time; the main screen only; sound and file copy aren't passed yet; the guest sees the normal arrow cursor rather than this PC's cursor shape. Windows doesn't let normal apps capture or control the lock screen or the "Do you want to allow changes" (UAC) prompt, so the guest sees those as frozen until you answer them here. The other device needs secure sign-in (NLA), which every current Microsoft client and FreeRDP have.
- Sharing this PC on Linux needs an X11 session (on Ubuntu, pick "Ubuntu on Xorg" at the sign-in screen); Wayland doesn't let apps capture the screen this way.
- The Linux arm64 build was compiled and checked but not run on a real Raspberry Pi here. The x64 build was run.
- Connect by ID was tested end to end against the relay running locally with Cloudflare's own tools (`wrangler dev`), including a full remote desktop session. It hasn't been tried on a live Cloudflare account from here, so the first deploy is yours; the Test button tells you whether it works.
- **Sign in with Cloudflare** couldn't be tried from here (no Cloudflare account in my test setup). It runs Cloudflare's own `wrangler` tool for you; if anything fails, the dialog shows what it printed and the manual steps still work.
- **Same Wi-Fi** finding uses a broadcast on UDP port 47231. Some guest or office Wi-Fi blocks devices from seeing each other; then type the PC's address instead, or use the relay. Windows Firewall asks the first time; allow it on private networks.
- Bluetooth isn't offered: it's far too slow for a remote desktop picture.
- Mac and Android aren't built yet; they're next.
- **Keyboard & mouse**: tested end to end here between two Linux screens (crossing, moving, typing, Scroll Lock coming back and letting go of held keys). The Windows side was compiled but not run on a real Windows PC from here. It needs both PCs on RemoteRust 0.7; Linux needs X11, not Wayland. Windows doesn't let any app press Ctrl+Alt+Del or use admin prompts or the lock screen on the other PC, and keys don't reach programs running as administrator there unless RemoteRust also runs as administrator. Only one PC's keyboard and mouse at a time, two PCs per link (not a chain of three or more yet). Copy and paste carries text, not files or pictures.
- On the "N" editions of Windows, install Microsoft's Media Feature Pack first (the app uses Windows' built-in video decoder for fast remote desktop).

## Credits

Remote desktop and hosting by IronRDP, SSH by russh, interface by egui. Fonts: Inter and JetBrains Mono (SIL Open Font License), icons: Phosphor (MIT). Licence texts are in the `licenses` folder.

## FAQ

**Is RemoteRust free?**
Yes. Every feature is free, with no account and no subscription.

**Is RemoteRust an AnyDesk alternative?**
For your own devices, yes: it connects by ID on the same Wi-Fi or hotspot, or from any network through a small relay on your own free Cloudflare account. Your connections don't go through anyone else's server.

**Does it work with Windows Remote Desktop and xrdp?**
Yes. It speaks standard RDP, so it connects to Windows PCs with Remote Desktop turned on and to Linux machines running xrdp. Share this PC is a standard RDP server too, so Windows Remote Desktop (mstsc) and the Windows App can connect to it.

**Can I share one keyboard and mouse between two computers?**
Yes. The Keyboard & mouse page works like Barrier or Synergy between Windows and Linux (X11) PCs.

**Is it safe?**
Secrets are stored encrypted (Argon2id and XChaCha20-Poly1305). Sharing only runs while you have it on, needs an access code, can ask you to Allow or Deny, and shows a sign on screen while someone is connected. Keyboard and mouse sharing is encrypted with a key made from its code.

**Does it run on a Raspberry Pi?**
Yes: use the Linux arm64 build on 64-bit Raspberry Pi OS. It's also a good way to reach a Pi from your PC over SSH with auto sudo.

**What about Mac, Android and iPhone?**
The Mac and Android builds come from GitHub Actions and work as clients (remote desktop, SSH, files, tunnels). Sharing this PC and keyboard and mouse sharing are Windows and Linux only for now. There's no iPhone app; iPhones and iPads can connect to a shared PC with Microsoft's Windows App.

## Build from source

```bash
cargo build --release
```

Windows and Linux packages: `bash scripts/package.sh`. macOS and Android builds: see `.github/workflows/build.yml` (the Android app is in `android/`, built with cargo-apk).

## Author

Made by **Aaditya Shah**: [LinkedIn](https://www.linkedin.com/in/skillaaditya/) · [GitHub](https://github.com/Aaditya-Shah)

## License

MIT ([LICENSE-MIT](LICENSE-MIT)) or Apache-2.0 ([LICENSE-APACHE](LICENSE-APACHE)), at your choice.

