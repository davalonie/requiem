# Requiem on a computer

The app for Windows, macOS and Linux signs in to your server, keeps playlists for when there is no network, and obeys the
media keys. Each file is in [the releases](https://github.com/davalonie/requiem/releases). The web does the same in a
browser, without downloads.

The files carry no paid certificate, so Windows and macOS warn before they open them the first time. Check that the file
comes from that page, and its SHA-256 against `SHA256SUMS`.

## Windows

Windows 10 or 11, 64 bits.

1. Download `Requiem-<version>-windows-x64-setup.exe` and open it. It installs for your user and does not ask for an
   administrator.
2. If you see **Windows protected your PC**, choose **More info → Run anyway**. SmartScreen says this of any program
   that few people have downloaded.
3. Open Requiem from the Start menu. Closing the window leaves it beside the clock, in the tray. **Salir** there, or
   Ctrl+Q, close it.

To update, open the installer of the new version. To remove it, **Settings → Apps → Installed apps**. Your downloads stay
in `%APPDATA%\io.github.davalonie.requiem` until you delete that folder.

## macOS

macOS 13.3 or later, with an Apple or an Intel processor. **Nobody has tried it on a real Mac.** GitHub builds it and its
tests pass there. If you try it, tell us in [#66](https://github.com/davalonie/requiem/issues/66).

1. Open `Requiem-<version>-macos-universal.dmg` and drag Requiem to Applications.
2. Open it. macOS refuses, because Apple has not checked it. Close the warning.
3. In **System Settings → Privacy & Security**, near the end, choose **Open Anyway** and confirm. The button is there for
   about an hour after the warning. Before macOS 15, Control-click on the app and **Open** also worked.
4. If your server is at home, allow it to find devices in your network.

Each version has another signature for macOS, as the app has none of Apple's. After an update it may ask again for the
Open Anyway, for the keychain password, where your session is, and for the network at home.

## Linux

- **DEB**, for Debian 13, Ubuntu 24.10 or later: `sudo apt install ./Requiem-<version>-amd64.deb`. `apt` brings
  what is missing.
- **AppImage**, for others with glibc 2.41 or later: `chmod +x` and open it. It installs nothing. **Settings → In the
  application menu** adds it to your menu, with its icon.

GNOME has no tray of its own. Without an extension, closing the window in silence closes the app.
