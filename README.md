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
> operated and for following your amateur radio licence. See
> [Disclaimer](#disclaimer).

## Features

* **Reflector linking in one click:** pick a reflector from a list of every
  known REF, XRF and XLX reflector, a "good first stops" list, upcoming nets,
  your favourites, or by searching by name, country, net or group. Picking a
  new reflector drops the old link first.
* **Who is talking:** callsign, location (from the callsign, optionally
  looked up on RadioID.net and HamDB), the D-STAR text message, and a
  recently heard list with signal-quality figures.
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
* **Accessible:** light and dark modes, seven colour themes including high
  contrast, adjustable text size, keyboard navigation and screen reader
  announcements.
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
5. Pick a reflector on the **Listen** page. To talk, set the radio's TO to
   CQCQCQ and key up.

REF reflectors use the DPlus network, which needs your callsign registered
with the D-STAR gateway system. XRF and XLX reflectors work without it.

## Requirements

* An Icom IC-9700 (tested on firmware 1.50) on the same network as the
  computer, wired Ethernet recommended.
* Windows 10/11, macOS 10.15 or later, or a 64-bit x86 Linux desktop.
* An amateur radio licence that permits D-STAR operation.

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
  with the rules of your licence and your country.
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
| `crates/ic9700-diag` | A command-line diagnostic tool that drives the engine against a real radio and writes logs. |
| `app/src-tauri` | The desktop app's Rust side: settings, credential store, logs, update check, and the commands the UI calls. The engine's `service` module does the work. |
| `app/ui` | The desktop app's interface (plain HTML, CSS and JavaScript). |

## Command-line diagnostic tool

For troubleshooting, `ic9700-diag` tests each piece on its own: the radio's
network login, the Terminal Mode stream, a reflector link, and everything
together.

### Getting the diagnostic tool

Each push builds the tool for Windows, macOS (Apple silicon) and Linux. Open
the latest run under the repository's **Actions** tab, then download the
`ic9700-diag-<your OS>` artifact at the bottom of the run page (you need to
be signed in to GitHub to download artifacts).

The builds are not code-signed yet, so:

* **Windows:** SmartScreen may warn. Choose *More info*, then *Run anyway*.
* **macOS:** after unzipping, run `xattr -d com.apple.quarantine ic9700-diag`
  and `chmod +x ic9700-diag` in Terminal.

To build it yourself instead, install Rust from <https://rustup.rs> and run
`cargo build --release -p ic9700-diag`. The program lands in `target/release/`.

### Preparing the radio

* **Network:** the radio has a fixed IP address on your LAN.
* **Network control:** turned on, with a network user name and password set
  (the same settings RS-BA1 uses). The control port is normally UDP 50001.
* **Mode:** DV. The tool can switch to DV for you with `--set-dv`.
* **Terminal Mode with Internal Gateway:** the gateway server address set to
  this PC's LAN IP address. The tool prints the address it will use when it
  starts.
* **Firewall on the PC:** allow inbound UDP 12345, 12346 and 40000 (the radio
  sends its gateway traffic to those). Windows and macOS usually ask the first
  time you run the `terminal` or `all` step; choose *Allow* for private
  networks. Close any other D-STAR gateway program on the PC first, since only
  one program can hold those ports.

### Running the diagnostic

**The easy way:** put the menu script next to the program and run it. On
Windows, double-click `IC9700-Diagnostic.bat`. On macOS or Linux, run
`./ic9700-diagnostic.sh` in a terminal. It asks for the radio's IP address,
network user name, your callsign and the password, then offers steps 1 to 4 below as a menu. The
password is never saved.

**By hand:**

Open a terminal (Command Prompt or PowerShell on Windows) in the folder with
the program. Set your callsign and the network password once, so the password
doesn't end up in your shell history:

```sh
# macOS / Linux
export ICOM_CALLSIGN='N0CALL'
export ICOM_PASSWORD='your radio network password'
# Windows PowerShell
$env:ICOM_CALLSIGN = 'N0CALL'
$env:ICOM_PASSWORD = 'your radio network password'
```

Then run the steps in order. Replace `192.168.1.50` with your radio's IP and
`radiouser` with the network user name. On Windows, type `.\ic9700-diag.exe`
instead of `./ic9700-diag`.

**Step 1: radio link.** Logs in, reads frequency and mode over CI-V for 30 s.

```sh
./ic9700-diag radio --radio-ip 192.168.1.50 --user radiouser
```

**Step 2: Terminal Mode stream.** Put the radio in Terminal Mode, then run
this and key up for a few seconds, two or three times.

```sh
./ic9700-diag terminal --only-radio 192.168.1.50 --seconds 120
```

**Step 3: reflector, listen only.** Links to REF030 C (or the one you choose)
and logs who is talking. REF reflectors use DPlus, which first registers
your callsign with the DPlus network, so the callsign must be registered
there (`--link-callsign`). XRF and XLX reflectors use DExtra.

```sh
./ic9700-diag reflector --reflector REF030 --module C --seconds 300
```

**Step 4: everything at once.** Logs in to the radio, acts as its gateway, and
links the reflector. Reflector audio is sent to the radio, so you should hear
it from the IC-9700.

```sh
./ic9700-diag all --radio-ip 192.168.1.50 --user radiouser --reflector REF030 --module C --seconds 300
```

Each run ends with a PASS/FAIL checklist and the path of its log folder
(under `ic9700-diag-logs/`). Each folder has:

* `diag.log`, the full debug log,
* `capture.jsonl`, every packet exchanged (the login packet has the user
  name and password blanked out),
* `summary.json`, what the run found.

**Zip the folders and send them back.** Only the newest 20 runs are kept.

Useful extras:

* `--set-dv` (radio, all) switches the radio to DV.
* `--civ 1a050001` sends any CI-V command and logs the reply (hex, without
  the `FE FE`/address/`FD` wrapper). Repeatable.
* `--host` (reflector, all) gives the reflector address directly instead of
  looking it up. Several can be given, separated by commas.
* Reflector addresses come from several lists merged together: a
  `reflectors-extra.txt` file in the folder you run from (yours, checked
  first), then for REF the reflector list the DPlus network sends back at
  registration, and for XRF/XLX Pi-Star's DExtra list and the XLX directory,
  and finally ircDDBGateway's lists bundled with the tool. Every address found is tried, host names first, and
  the one that accepts the link is used. To add one by hand, put a line such
  as `XRF030 xrf030.example.org` in `reflectors-extra.txt`.
* `--no-audio` (radio, all) skips asking the radio for its audio stream, to
  test whether the radio needs it.
* `-v` shows debug detail on screen too.
* `ic9700-diag analyze <capture.jsonl>` replays a capture and prints stream
  health.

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
