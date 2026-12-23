# RustySonus

Play music or talk with people over the internet with little delay, even on bad WiFi. Peer to peer, encrypted, written in Rust. Inspired by [SonoBus](https://github.com/sonosaurus/sonobus), but not compatible with it.

## Download

Get the Mac or Windows version from [the latest release](https://github.com/christellevs/rustysonus/releases/latest).

Neither is signed with a paid certificate yet, so your computer asks once whether you trust it:

- **Mac:** open the disk image, drag the app to Applications and open it. Press Done on the warning, then go to System Settings, Privacy & Security, scroll down and press Open Anyway.
- **Windows:** run the file. On the blue window, press More info, then Run anyway.

Pushing a tag such as `v0.1.0` builds both and publishes a release.

## Build it yourself

    scripts/bundle-mac.sh && open "target/RustySonus.app"     # Mac app
    cargo run --release                                          # any desktop

One person presses **Start a room** and sends the invite. Friends open the app, paste the invite and press **Join**. On a Mac, clicking the invite link also works.

Friends can be on any network. A small meeting server introduces everyone, then sound goes directly between people. When two networks do not allow that, the server passes the encrypted sound on.

To run your own meeting server on a Linux machine with a public address, allow incoming UDP port 47900 in its firewall, then:

    deploy/deploy.sh HOST

and enter its address under **More ways to meet**. Rooms can also stay on your own computer. For friends elsewhere, that needs a router that opens ports by itself, which `rustysonus router` checks.

To hear it cope with bad WiFi alone, start a room, copy its invite, then run:

    rustysonus partner "INVITE" --bad-wifi

Use wired headphones. There is no echo cancellation.

## What it does about bad WiFi

- **Repeats instead of asking again.** Each packet also carries recent audio, so a lost packet is repaired by the next one. How far back it reaches follows the loss bursts actually seen.
- **Never falls behind.** When WiFi freezes, the gap is concealed and playback carries on in real time. SonoBus refills its buffer after a gap, and that delay stays.
- **Chooses its delay from measurements.** It weighs each extra millisecond against the dropouts it would prevent. *Less delay / Fewer dropouts* sets that balance.
- **Recovers quickly.** Old trouble is forgotten after ten seconds, and delay shrinks by removing matching slivers of sound.
- **Sends fewer packets on poor links**, because WiFi pays per packet more than per byte.
- **Says whose connection is at fault**, by watching the hop to your own router.

## Measured against SonoBus

`bench/run.sh` runs SonoBus's own C++ audio engine (1.7.2) and this one through the same simulated networks. Delay is measured from the sound itself. It includes 10 ms of network, but no sound card. Averages of three 60-second runs; "damaged" is the share of 20 ms slices that no longer match the original.

| Network | This, default | SonoBus, Auto (its default) |
|---|---|---|
| Ethernet | 19 ms, 0.0% damaged | 22 ms, 0.2% |
| Good WiFi | 30 ms, 0.7% | 42 ms, 1.6% |
| Bad WiFi | 73 ms, 1.4% | 111 ms, 4.5% |
| Awful WiFi | 138 ms, 2.5% | 114 ms, 13.8% |
| Awful for 20 s, then fine: delay at the end | 24 ms | 106 ms |

Limits of this comparison: the networks are simulated, SonoBus's automatic buffer rules were re-created from its source around its real engine, and a fixed 80 ms SonoBus buffer damages less on good and bad WiFi (0.0% and 0.3%) at 96 and 126 ms.

    bench/run.sh 60 11 12 13 > bench/out/all.tsv && python3 bench/summary.py bench/out/all.tsv

## Not here yet

Browser guests, DAW plugins, phones, public room list, sending more than two channels, uncompressed audio, reverb and EQ, soundboard and file playback, IPv6.

## Privacy

Anyone with an invite can join that room, until its owner presses **Cancel old invites** and starts a new room. Audio and chat are encrypted between each pair of people (Noise, ChaCha20-Poly1305). The server sees IP addresses and a scrambled room id, not names, passwords or audio. A room without a password is only as private as its name is hard to guess. People in a room can see each other's IP address.

## License

GPL-3.0-or-later.
