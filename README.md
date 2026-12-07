# IC-9700 D-STAR: link an Icom IC-9700 to D-STAR reflectors over Ethernet

A free, open-source desktop app for **Windows, macOS and Linux** that connects
an **Icom IC-9700** to **D-STAR reflectors (REF, XRF and
XLX)** using only the radio's **LAN port**. No hotspot, no DV dongle, no
Raspberry Pi, no USB cable and no router port forwarding.

The radio runs in D-STAR **Terminal Mode with the Internal Gateway**, and this
app acts as its gateway on your home network. All audio stays on the radio:
you listen and talk with the IC-9700 itself, and the app links it to
reflectors over the internet using the DPlus and DExtra protocols.

> **Experimental software, use at your own risk.** This is a free hobby
> project, provided "as is" with **no warranty of any kind**. It is not made,
> endorsed or supported by Icom. You are responsible for how your station is
> operated and for following your amateur radio license. See
> [Disclaimer](#disclaimer).

## Features

* **Reflector linking in one click:** pick a reflector from a list of every
  known REF, XRF and XLX reflector, a "good first stops" list, upcoming nets,
  your favorites, or by searching by name, country, net or group. Picking a
  new reflector drops the old link first.
* **Who is talking:** callsign, location (from the callsign, optionally
  looked up on RadioID.net and HamDB), the D-STAR text message, and a
  recently heard list with signal-quality figures.
* **Distance and bearing:** how far away each station is, in miles or
  kilometers, from the GPS position in its transmission when it sends one,
  otherwise from its callsign record.
* **QRZ.com lookups (optional):** sign in with your own QRZ account (an XML
  Data subscription gives the full record) to see each station's name and
  exact location. The login is kept in the system credential store and only
  sent to QRZ.
* **Guided radio setup:** the exact IC-9700 menu paths and values for
  Terminal Mode, each step turning green once the app can see it is right.
* **Smooth audio:** a playout buffer that rides out network jitter, holds a
  second overlapping transmission back instead of cutting in, and copes with
  senders whose clocks run slow.
* **Test The Audio:** play the last transmission again, or an echo test
  (parrot) that plays you back through the radio.
* **Security:** the radio login is kept in the operating system's credential
  store (Windows Credential Manager, macOS Keychain or the Linux Secret
  Service), never in plain files or logs. The gateway only accepts packets
  from your radio.
* **On-air check:** while you transmit, the app shows whether your voice is
  actually reaching it and which reflector it's going to.
* **Logging:** a Log button on Recently Heard sends the contact to your
  logging program over UDP, as a WSJT-X "Logged ADIF" message (Log4OM,
  JTAlert, GridTracker, HRD via JTAlert) or a plain ADIF record, with the
  name, grid square and distance when they are known.
* **Accessible:** light and dark modes, color themes including Night Red
  and High Contrast, panels you can fold away, adjustable text size,
  keyboard navigation and screen reader announcements.
* **Diagnostics:** stream health, playout statistics, logs and a one-click
  diagnostics zip for troubleshooting.

## Download and install

Get the latest version from the
[Releases page](https://github.com/AlarmGuyPro/Icom9700_DStar_Tools/releases/latest).

| Platform | File |
| --- | --- |
| Windows 10 and 11 | `IC9700-DSTAR_<version>_x64-setup.exe` (installs for your user, no admin rights needed) |
| macOS 10.15 or later, Intel and Apple silicon | `IC9700-DSTAR_<version>_universal.dmg` |
| Debian, Ubuntu, Raspberry Pi OS (x86-64) | `IC9700-DSTAR_<version>_amd64.deb` |
| Any x86-64 Linux | `IC9700-DSTAR_<version>_amd64.AppImage` |

The installers are not code-signed, so the first launch shows a warning:

* **Windows:** if "Windows protected your PC" appears, click **More info**,
  then **Run anyway**.
* **macOS:** if macOS won't open it, go to **System Settings › Privacy &
  Security** and click **Open Anyway**.

## Quick start

1. Connect the IC-9700's LAN port to your network and give the radio an
   address that doesn't change (a fixed IP on the radio, or a DHCP
   reservation in your router).
2. On the radio, turn on **Network Control** and set a network user name and
   password (MENU › SET › Network).
3. Open the app, fill in the radio's address, the network login and your
   callsign on the **Setup** page, and press **Connect**.
4. Follow the Setup page's steps to put the radio in **Terminal Mode** with
   the Internal Gateway pointing at your computer.
5. Pick a reflector on the **Operate** page. To talk, set the radio's TO to a
   Gateway CQ for the reflector, such as `/REF030C` (the app has a button for
   it), and key up. In Terminal Mode a plain CQCQCQ stays on the radio.

REF reflectors use the DPlus network, which needs your callsign registered
with the D-STAR gateway system. XRF and XLX reflectors work without it.

## Requirements

* An Icom IC-9700 (tested on firmware 1.50) on the same network as the
  computer, wired Ethernet recommended.
* Windows 10/11, macOS 10.15 or later, or a 64-bit x86 Linux desktop.
* An amateur radio license that permits D-STAR operation.

## Disclaimer

This software is **free, experimental code** written by a radio amateur for
other radio amateurs. It is provided **"as is", without warranty of any
kind**, express or implied, including but not limited to the warranties of
merchantability, fitness for a particular purpose and non-infringement. In
no event shall the authors or contributors be liable for any claim, damages
or other liability, including damage to equipment, lost data, or regulatory
consequences, arising from the use of or inability to use this software.
**You use it entirely at your own risk.**

* You are solely responsible for the operation of your station, including
  any transmission made while this software is running, and for complying
  with the rules of your license and your country.
* Before relying on it, test it in a way that cannot cause harm (for example
  listening only, or a low-power test).
* This project is not affiliated with, endorsed by or supported by Icom
  Inc., JARL, or any reflector or gateway network. Icom and IC-9700 are
  trademarks of Icom Inc. D-STAR is a digital radio standard developed by
  the JARL. Other names are trademarks of their respective owners.

The full terms are in the [GNU General Public License v3](LICENSE), sections
15 (Disclaimer of Warranty) and 16 (Limitation of Liability).

## Building from source

Install Rust from <https://rustup.rs> and Node.js 20 or later. On Linux also
install `libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev
libayatana-appindicator3-dev libdbus-1-dev`. Then:

```sh
cd app
npm ci
npx tauri build
```

`cargo test --workspace` runs the tests. Pushing a `v*` tag, or running the
**Release** workflow from the Actions tab, builds every installer onto a
draft release.

## Layout

| Path | What it is |
| --- | --- |
| `crates/dstar-engine` | The protocol engine, as a library. Radio control over LAN (`icom`), the Terminal Mode gateway (`g3`), the DPlus and DExtra reflector clients (`dplus`, `dextra`), D-STAR packet formats (`dstar`), the playout buffer (`playout`), stream health (`health`, `streams`), packet capture (`capture`). |
| `app/src-tauri` | The desktop app's Rust side: settings, credential store, logs, update check, and the commands the UI calls. The engine's `service` module does the work. |
| `app/ui` | The desktop app's interface (plain HTML, CSS and JavaScript). |

## Troubleshooting

The Status page marks anything that isn't normal and says what to do. The
Debug page has Test The Audio, stream health and the log. **Download
Diagnostics** on the Debug page saves a zip (settings without the login,
logs and a packet recording) to attach to a
[problem report](https://github.com/AlarmGuyPro/Icom9700_DStar_Tools/issues/new/choose).

For developers, `cargo run -p dstar-engine --example replay_playout --
<packets.jsonl>` replays the packet recording from a diagnostics zip through
the playout buffer and prints its statistics.

## Known limitations

* Terminal Mode can't be switched on over the network, so the Setup page
  walks you through the one radio menu that does it.
* The radio's firmware version can't be read over the network; enter it on
  the Setup page if you want it in diagnostics.
* DCS reflectors aren't supported (REF, XRF and XLX are).
* Linux builds are for 64-bit x86 only.
* The installers aren't code-signed (see above).

## Credits and license

GPL-3.0-or-later. See [LICENSE](LICENSE). Bug reports and suggestions are
welcome in [Issues](https://github.com/AlarmGuyPro/Icom9700_DStar_Tools/issues).

Protocol details follow these GPL projects:

* [xlxd](https://github.com/LX3JL/xlxd) by LX3JL, with the Terminal Mode
  (G3) handler by YO2LOJ,
* [ircDDBGateway](https://github.com/g4klx/ircDDBGateway) by G4KLX,
* [wfview](https://gitlab.com/eliggett/wfview), which builds on kappanhang
  (HA2NON, ES1AKOS, W6EL), for the Icom network protocol.
