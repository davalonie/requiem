# Requiem on an iPhone

The app is not in the App Store. Each release has a file, `Requiem-<version>-ios-unsigned.ipa`, that you sign with your
own Apple account, free of charge. It needs iOS 16.4 or later. A computer is needed once.

**What a free Apple account allows.** The signature lasts 7 days, so a program renews it before it ends. At most three
apps signed this way can be on the iPhone at the same time, and the program that renews may be one of them. If a
signature ends, the app does not open until it is renewed. Your downloads and your session are still there.

## Install it

[SideStore](https://sidestore.io) renews its own apps on the iPhone, without a computer. [iloader](https://iloader.app)
installs it.

1. On the iPhone, install **LocalDevVPN** from the App Store. SideStore needs it on while it installs or renews. The
   traffic does not leave the phone.
2. On a computer, install iloader from [its page](https://iloader.app). Windows also needs Apple's iTunes, and some
   Linux systems `usbmuxd`.
3. Connect the iPhone with a cable, unlock it and accept the computer. In iloader, sign in with your Apple account and
   choose **SideStore**. An account made only for this keeps your main one apart.
4. On the iPhone, open **Settings → General → VPN & Device Management** and trust your account. Turn on **Settings →
   Privacy & Security → Developer Mode**, which restarts the phone.
5. Download the IPA of Requiem [from the releases](https://github.com/davalonie/requiem/releases) in Safari. In
   SideStore, turn LocalDevVPN on, open **My Apps**, touch **+** and choose the file.
6. Open Requiem, type the address of your server, such as `https://music.example.com` or `http://192.168.1.50:8000`,
   and your name and password. At home, allow it to find devices in your network.

SideStore renews by itself now and then, with LocalDevVPN on. Look at the days left in **My Apps** once a week at first,
and touch the number to renew by hand.

**Without SideStore.** [AltStore Classic](https://altstore.io) does the same with a program on your computer, AltServer,
which must be on, in the same Wi-Fi, some time each week. If you already have a server at home,
[AltKeeper](https://github.com/BartolomeoRusso9/altkeeper) can take AltServer's place in Docker. Its authors call it
experimental. These programs are not ours: get them only from their own pages, because you give them your Apple account.

## Update it

Install the new IPA in the same way, over the one you have, **with the same Apple account**. The session and the
downloads stay. Requiem says when there is a new version, but on an iPhone it cannot install it for you. Removing the app
removes its downloads too.

## What is different from Android

- Downloads only use Wi-Fi. iOS makes them, also with the app closed, and decides when.
- There is no Android Auto and no CarPlay, which needs Apple's permission. In a car, Requiem works over Bluetooth like
  any player: title, cover and buttons.
- Signing in with Authentik is not there yet. Use the name and password of Requiem.

## If something goes wrong

| What happens | What to do |
| --- | --- |
| The app does not open, or says it is no longer available | The signature ended. Renew it in SideStore, with LocalDevVPN on |
| «Untrusted developer» | Step 4: trust your account |
| It does not find the server at home | **Settings → Privacy & Security → Local Network**, turn Requiem on |
| A download waits for hours | Open the app with Wi-Fi. Low Data Mode and Low Power Mode delay them |

## Trying a version

Nobody of the project has an iPhone, so what is known comes from Apple's simulator and from you. Each round takes some
15 minutes. Write down the model, the version of iOS and how you installed it, and the number of what failed.

**Round 1, the music**

1. Install the app and sign in. Close it, open it again: you are still in.
2. Play a song of a playlist. Lock the phone and wait until the next one starts by itself.
3. With the phone locked, pause, go on and pass a song. The title and the cover are right.
4. Ask somebody to call you, or set a timer that rings. The music stops and comes back after.
5. Connect headphones or a car by Bluetooth and disconnect them. The music stops, it does not go on through the speaker.
6. Play a song that is not in your library, from Search.

**Round 2, without network**

1. Download a playlist, leave the app at once and lock the phone. Ten minutes later it is whole.
2. Turn on Airplane Mode and open the app. The playlist opens and plays, also after closing the app.
3. Start a song of the server at home and walk out of the Wi-Fi. Say how long the silence is, if there is any.
4. In **More → Settings**, choose the data saver **Always**. A song that is not downloaded plays.

**Round 3, a week later**

1. The signature was renewed without you, or say what you had to do.
2. Install the next version over this one. You are still signed in and the downloads are there.
3. Say how much battery Requiem took in **Settings → Battery**, and how many hours you listened.
