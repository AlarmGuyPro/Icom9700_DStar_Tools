# IC-9700 D-STAR Tools

A cross-platform app (Windows, macOS, Linux) that links an Icom IC-9700 to
D-STAR reflectors using **only the radio's Ethernet port**. The radio runs in
D-STAR Terminal Mode with Internal Gateway, and this app is its gateway on
your LAN. All audio stays on the radio. No USB cable, no hotspot, and no
router port forwarding.

**Status: stage 2, first test build of the desktop app (listen only).** The
stage 1 diagnostic proved every protocol piece on a real IC-9700 (firmware
1.50): the LAN login and CI-V, the Terminal Mode gateway, DPlus and DExtra
reflector links, and reflector audio played on the radio.

## The desktop app

`app/` is a Tauri app with four pages:

* **Listen:** who is talking now (callsign, suffix and text message, kept on
  screen after they stop), a reflector picker with good first stops,
  favourites and search across every REF, XRF and XLX reflector, and a
  recently heard list.
* **Setup:** radio address, network user and password (kept in the system
  keychain), callsign, and a step-by-step guide to the radio settings the app
  can't change itself, with the exact menu paths and values. Each step turns
  green once the app can see it is right. Also the reflector list sources,
  with a download button and automatic refresh.
* **Status:** app version, radio model, firmware, mode, the gateway and the
  reflector link.
* **Debug:** lost frames and jitter for every transmission, playout to the
  radio, and the log (log files older than 14 days are deleted).

When the app closes it unlinks, puts the radio's mode back to what it was,
and logs out. If it crashed, the old mode is put back the next time it
connects. Terminal Mode itself has to be turned off on the radio, and the
app says how when you close it.

Each push builds installers for Windows, macOS and Linux (the
`ic9700-dstar-app-<OS>` artifact on the Actions run). To build it yourself:
`cd app && npm install && npx tauri build`.

## Layout

| Path | What it is |
| --- | --- |
| `crates/dstar-engine` | The protocol engine, as a library. Radio control over LAN (`icom`), the Terminal Mode gateway (`g3`), the DExtra reflector client (`dextra`), D-STAR packet formats (`dstar`), stream health (`health`, `streams`), packet capture (`capture`). |
| `crates/ic9700-diag` | The command-line diagnostic tool that drives the engine against a real radio and writes logs to send back. |
| `app/src-tauri` | The desktop app's Rust side: settings, keychain, logs, and the commands the UI calls. The engine's `service` module does the work. |
| `app/ui` | The desktop app's interface (plain HTML, CSS and JavaScript). |

## Getting the diagnostic tool

Each push builds the tool for Windows, macOS (Apple silicon) and Linux. Open
the latest run under the repository's **Actions** tab, then download the
`ic9700-diag-<your OS>` artifact at the bottom of the run page.

The builds are not code-signed yet, so:

* **Windows:** SmartScreen may warn. Choose *More info*, then *Run anyway*.
* **macOS:** after unzipping, run `xattr -d com.apple.quarantine ic9700-diag`
  and `chmod +x ic9700-diag` in Terminal.

To build it yourself instead, install Rust from <https://rustup.rs> and run
`cargo build --release -p ic9700-diag`. The program lands in `target/release/`.

## Preparing the radio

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

## Running the diagnostic

**The easy way:** put the menu script next to the program and run it. On
Windows, double-click `IC9700-Diagnostic.bat`. On macOS or Linux, run
`./ic9700-diagnostic.sh` in a terminal. It asks for the radio's IP address,
network user name and password, then offers steps 1 to 4 below as a menu. The
password is never saved.

**By hand:**

Open a terminal (Command Prompt or PowerShell on Windows) in the folder with
the program. Set the network password once so it doesn't end up in your shell
history:

```sh
# macOS / Linux
export ICOM_PASSWORD='your radio network password'
# Windows PowerShell
$env:ICOM_PASSWORD = 'your radio network password'
```

Then run the steps in order. Replace `192.168.1.50` with your radio's IP and
`morgan` with the network user name. On Windows, type `.\ic9700-diag.exe`
instead of `./ic9700-diag`.

**Step 1: radio link.** Logs in, reads frequency and mode over CI-V for 30 s.

```sh
./ic9700-diag radio --radio-ip 192.168.1.50 --user morgan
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
./ic9700-diag all --radio-ip 192.168.1.50 --user morgan --reflector REF030 --module C --seconds 300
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

## Known unknowns

* The radio's firmware version doesn't appear to be readable over CI-V. The
  status page may have to show it from what you enter, or from the radio's
  network login if the diagnostic finds it there.
* Whether Terminal Mode itself can be switched on over CI-V is unconfirmed.
  If not, the app will walk you through that one radio menu setting.
* The gateway replies (the UR, RPT1 and RPT2 the app hands back when you key
  up) follow xlxd's terminal handler. The diagnostic logs exactly what the
  radio asks for, so they can be tuned.

## Credits and license

GPL-3.0-or-later. See [LICENSE](LICENSE).

Protocol details follow these GPL projects:

* [xlxd](https://github.com/LX3JL/xlxd) by LX3JL, with the Terminal Mode
  (G3) handler by YO2LOJ,
* [ircDDBGateway](https://github.com/g4klx/ircDDBGateway) by G4KLX,
* [wfview](https://gitlab.com/eliggett/wfview), which builds on kappanhang
  (HA2NON, ES1AKOS, W6EL), for the Icom network protocol.
