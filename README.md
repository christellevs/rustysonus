# RustySonus

Play music or talk with people over the internet with little delay, even on bad WiFi. Peer to peer, encrypted, written in Rust. Inspired by [SonoBus](https://github.com/sonosaurus/sonobus), but not compatible with it.

## Download

Get the Mac, Windows or Ubuntu version from [the latest release](https://github.com/christellevs/rustysonus/releases/latest).

- **Mac:** open the disk image, drag the app to Applications and open it.
- **Windows:** run the file. On the blue window, press More info, then Run anyway.
- **Ubuntu 22.04 or newer:** double-click the file and press Install, or run `sudo apt install ~/Downloads/RustySonus-Ubuntu.deb`.

Pushing a tag such as `v0.1.0` builds all three and publishes a release. The Mac build is signed when the repository has the secrets named in `.github/workflows/release.yml`.

## Build it yourself

    scripts/bundle-mac.sh && open "target/RustySonus.app"     # Mac app
    scripts/bundle-linux.sh                                      # Ubuntu package
    cargo run --release                                          # any desktop

One person presses **Start a room** and sends the invite. Friends open the app, paste the invite and press **Join**. On a Mac or Ubuntu, clicking the invite link also works.

Friends can be on any network. A small meeting server introduces everyone, then sound goes directly between people. When two networks do not allow that, the server passes the encrypted sound on.

To run your own meeting server on a Linux machine with a public address, allow incoming UDP port 47900 in its firewall, then:

    deploy/deploy.sh HOST

and enter its address under **More ways to meet**. Rooms can also stay on your own computer. For friends elsewhere, that needs a router that opens ports by itself, which `rustysonus router` checks.

To hear it cope with bad WiFi alone, start a room, copy its invite, then run:

    rustysonus partner "INVITE" --bad-wifi

**Test my microphone and headphones**, on the first screen, records you for four seconds and plays it back. It also says when your headphones play too late to keep time with others, as Bluetooth ones do.

The metronome is shared: anyone in the room can start, stop or change it, and everyone hears it, whether or not they use *Hear myself*.

Use wired headphones. Without them, the app closes your microphone while only your speakers are heard, which also cuts very quiet playing.

## What it does about bad WiFi

- **Repeats instead of asking again.** Each packet also carries recent audio, so a lost packet is repaired by the next one. How far back it reaches follows the loss bursts actually seen.
- **Never falls behind.** When WiFi freezes, the gap is concealed and playback carries on in real time. SonoBus refills its buffer after a gap, and that delay stays.
- **Chooses its delay from measurements.** It weighs each extra millisecond against the dropouts it would prevent. *Less delay / Fewer dropouts* sets that balance.
- **Recovers quickly.** Old trouble is forgotten after ten seconds, and delay shrinks by removing matching slivers of sound.
- **Sends fewer packets on poor links**, because WiFi pays per packet more than per byte.
- **Says whose connection is at fault**, by watching the hop to your own router.

## Automatic

While **Automatic** is on, which it is unless you turn it off, the app keeps adjusting to whoever is in the room:

- **Delay, for each person.** Near friends get the shortest delay. With far ones, where playing in time is lost anyway, clean sound comes first. Dropouts earn more caution, given back once they stop.
- **Your microphone level**, slowly, so that playing softly stays soft.
- **Each friend's volume**, so nobody is much louder than the rest.
- **Room noise and speaker echo.** Steady noise is turned down. Without headphones, what your speakers play is kept out of your microphone.
- **Quality**, by how many people are listening and how well it reaches them.
- **Sound card buffer.** It starts small, shrinks after rooms without trouble, and grows when your computer is too busy to keep up.

Moving a control yourself keeps that one as you set it. Press **Automatic** to hand it back.

## Measured against SonoBus

`sh bench/run.sh` runs SonoBus's own C++ audio engine (1.7.2) and this one through the same simulated networks. Delay is measured from the sound itself. It includes 10 ms of network, but no sound card. Averages of three 60-second runs; "damaged" is the share of 20 ms slices that no longer match the original.

| Network | This, default | SonoBus, Auto (its default) |
|---|---|---|
| Ethernet | 19 ms, 0.0% damaged | 22 ms, 0.2% |
| Good WiFi | 26 ms, 1.1% | 42 ms, 1.6% |
| Bad WiFi | 44 ms, 4.2% | 111 ms, 4.5% |
| Awful WiFi | 77 ms, 8.5% | 114 ms, 13.8% |
| Awful for 20 s, then fine: delay at the end | 23 ms | 106 ms |

"Default" is where **Automatic** starts with near friends. It adds delay when there are dropouts, which the comparison leaves out. Moving the slider to *Fewer dropouts* does the same.

Limits of this comparison: the networks are simulated, SonoBus's automatic buffer rules were re-created from its source around its real engine, and a fixed 80 ms SonoBus buffer damages less on good and bad WiFi (0.0% and 0.3%) at 96 and 126 ms.

    sh bench/run.sh 60 11 12 13 > bench/out/all.tsv && python3 bench/summary.py bench/out/all.tsv

## Not here yet

Browser guests, DAW plugins, phones, public room list, sending more than two channels, uncompressed audio, reverb and EQ, soundboard and file playback, IPv6.

## Privacy

Anyone with an invite can join that room, until its owner presses **Cancel old invites** and starts a new room. Audio and chat are encrypted between each pair of people (Noise, ChaCha20-Poly1305). The server sees IP addresses and a scrambled room id, not names, passwords or audio. A room without a password is only as private as its name is hard to guess. People in a room can see each other's IP address.

## License

GPL-3.0-or-later.
