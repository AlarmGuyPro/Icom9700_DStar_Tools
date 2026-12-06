# Security

## Reporting a problem

If you find a security problem, please report it privately rather than in a
public issue: open the repository's **Security** tab and choose **Report a
vulnerability**. Please include the app version, your operating system and
the steps to reproduce it.

This is a free hobby project maintained in spare time, so there is no
guaranteed response time, but reports are taken seriously.

## What the app does to stay safe

* The radio's network user name and password are kept in the operating
  system's credential store (Windows Credential Manager, macOS Keychain or
  the Linux Secret Service). They are never written to the settings file,
  the logs, packet recordings or the diagnostics zip.
* The Terminal Mode gateway only accepts packets from the radio's IP address.
* Text from the network (callsigns, messages, reflector lists) is only ever
  shown as text in the app.
* Callsign lookups send only a plain callsign.
* The app's page can't open links or files itself; the app's own commands
  only open QRZ.com, this project's GitHub pages and the log folder.

The software comes with no warranty; see the Disclaimer in the README.
