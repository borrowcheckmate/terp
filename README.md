# Terp

**Terp is a MeshCore repeater firmware in Rust, tested on a simulated mesh next to the official one.**

<p align="center">
  <img src="docs/src/mesh.svg" width="640" alt="Animation of one message spreading through twelve simulated repeaters">
</p>
<p align="center"><em>One message crossing twelve repeaters, recorded from the real firmware code.</em></p>
<p align="center"><a href="https://borrowcheckmate.github.io/terp/tools/mesh-viewer.html"><strong>▶ Watch the simulated mesh</strong></a>: spam, replays and advert floods against this firmware and the official one, side by side. Simulated, not measured on radios.</p>

A repeater is a radio that passes messages on, so that they reach further. Terp replaces the
official firmware on one, and works together with the official MeshCore firmware and apps.

**[Get started](docs/src/start.md)** · [Switch from the official firmware](docs/src/switch.md) ·
[Setup page](https://borrowcheckmate.github.io/terp/setup.html) · [Settings](CONFIG.md) ·
[Command line](docs/src/commands.md#from-the-command-line) ·
[Problems](docs/src/problems.md)

> [!WARNING]
> Terp has no finished release yet. Of the boards only the RAK4631 has run it on a real mesh, for
> 31 hours in a row. Keep a USB cable at hand.

## What makes it different

* **Recorded messages can't flood the mesh again.** Anyone can record messages and send them
  again later. Terp remembers the last 1024 to 2048 packets, the official firmware 160.
* **One node can't fill the mesh with adverts.** Terp repeats 3 of them, then one an hour.
* **Junk on the Public channel and spam of direct messages are held back.** Junk with made-up
  contents on Public and hashtag channels is dropped, and flooded direct messages are limited,
  more strictly while the repeater is busy.
* **A stuck radio doesn't need a visit.** Terp starts it again and resets it, and as a last
  resort the watchdog reboots the board.
* **Every change is tested on a whole mesh.** Complete repeaters run together on a simulated
  radio channel, next to the official firmware. You can
  [play it back in a browser](CONTRIBUTING.md#simulated-mesh).
* **Switching keeps your repeater.** Terp takes over the key and the settings of the official
  firmware. On Heltec boards that also works over Wi-Fi.
* **A power cut doesn't cost you the settings.** A save never touches the previous settings
  until the new ones are written and checked.
* **Ready for the Dutch mesh.** Radio settings, regions and limits follow its advice. For
  another mesh, [change them](CONFIG.md#another-country-or-mesh).
* **A room on the same board.** Terp can run a [room server](CONFIG.md#room-server) next to the
  repeater, which keeps its posts when it restarts. The repeater's own work goes first.
* **Written in Rust.** Broken or malicious packets can't overwrite memory, every queue has a
  limit, and the packet decoder is fuzzed.

## Performance

How many real messages reach the repeaters of a simulated village, with the official firmware
1.19.0 and with Terp. Both use the settings of the Dutch mesh: SF7 at 62.5 kHz, coding rate 4/5,
and its regions and limits. Links differ in strength, as in a real mesh: far radios hear each
other over weak links that lose packets. The chip's sensitivity is from its datasheet; how
signals weaken with distance, how much they fade and what a short preamble costs are assumed.

<p align="center">
  <img src="docs/src/performance.svg" width="720" alt="Bar chart of the messages that arrive with both firmwares. The numbers are in the table linked below.">
</p>
<p align="center"><a href="docs/src/performance.md">The numbers of the chart as a table</a></p>

* **Normal and busy traffic:** about level. At 10 messages a minute both deliver 98%. At
  30 Terp delivers 1 point more from one phone, and as much from several places. At 45 from
  several places it delivers 2 points more. [Issue 47](https://github.com/borrowcheckmate/terp/issues/47) has the details.
* **Direct messages with a known route:** on the first try, 86% arrive over 2 hops and 79% over 9,
  with the official firmware 75% and 35%. With half of the repeaters on Terp it is 80% and 50%.
  See the [tables](docs/src/simulated-mesh.md#known-routes-and-dense-meshes).
* **A dense mesh:** at 30 messages a minute Terp delivers 84%, the official firmware 56%.
* **Highest message rate:** level. From one phone, 90% of the messages arrive up to 22 a minute
  with both: 85 and 86% of the theoretical limit of 26 a minute, which is the same for both.
  This was measured before links differed in strength.
  See the [table](docs/src/simulated-mesh.md#highest-message-rate).
* **Replayed messages:** Terp keeps 90 to 98%, the official firmware 37 to 51%.
* **Adverts of one node:** Terp keeps 98%, the official firmware 63%.
* **Junk on the Public channel:** Terp drops it and keeps 98%, the official firmware 48%.
* **Flooded direct-message spam:** Terp limits it and keeps 78% of the real direct messages, the
  official firmware 47%. When the spammer reaches several repeaters, each passes its own share
  ([issue 99](https://github.com/borrowcheckmate/terp/issues/99)).
* **Junk on a channel the repeater can't read is not solved.** Both keep about half. To a
  repeater it looks like real messages. The work on this is in
  [issue 11](https://github.com/borrowcheckmate/terp/issues/11).
* **Spam in another region:** both keep about half by default. Before links differed in
  strength, `set dc.gate on` raised Terp to 99%. It is off, as it can cut off real messages of
  other regions.

Read this as a comparison in simulation, not as a prediction for a real mesh. None of these
numbers were measured with radios. The [simulated mesh](docs/src/simulated-mesh.md) page has all
numbers and how to measure them yourself.

## Compared with the official firmware

| | Official 1.19.0 | Terp |
| --- | --- | --- |
| Packets remembered, against replays | 160 | **1024 to 2048** |
| Junk on the Public and hashtag channels | Repeated | **Dropped** |
| A routed packet the next repeater didn't pass on | Lost | **Sent again, up to 3 times** |
| Floods the neighbours already have | Repeated | **Left out when a lot is on the air** |
| Flooded direct messages | No limit | **20 a minute, 5 while busy** |
| Sheds floods of other regions while busy | No | Optional, `dc.gate`, off by default |
| Fixed wait before forwarding a flood | None | None |
| Radio that fails | Halts if it fails to start | **Retries and resets it, the watchdog reboots as a last resort** |
| Power cut while saving settings | Can lose them | **Keeps the previous ones** |
| Checks that the channel is free before sending | Off by default | **On** |
| Room server | On a device of its own | **Next to the repeater**, off by default |
| Telnet and MQTT reports over Wi-Fi | No | **Yes**, on Heltec boards |
| Boards | **Many** | 7 |
| Sensors | **Many, and GPS** | Temperature of the chip; on the RAK4631 also the I²C sensors of the official firmware and a RAK12500 or serial GPS |
| In use | **Widely** | Little |

## Boards

| Board | State |
| --- | --- |
| RAK4631 | Tested: [what ran and what didn't](https://github.com/borrowcheckmate/terp/issues/112) |
| Heltec V3, Heltec V4.3, Heltec T096, Seeed Solar P1, Seeed XIAO nRF52840 | Not tested with Terp. The original project reports that MCRS works |
| Heltec WSL3, other revisions of the Heltec V4 | Not tested |
| Seeed Solar P1 Pro | Not tested. It uses the firmware of the P1 |

## Install

1. [Make a backup](docs/src/switch.md) if the board already is a repeater.
2. [Get the firmware and install it](docs/src/install.md).
3. Set a password and a name. The password is `meshcore` until you do.

You can manage it from the MeshCore app, over USB, and on Heltec boards over Telnet. See the
[everyday commands](docs/src/commands.md).

## Where it comes from

Terp started as a fork of MCRS, which Neil Alexander wrote, in
[neilalexander/mcrs](https://github.com/neilalexander/mcrs). Most of the code is still his. Terp is
its own project now. General fixes are offered to the original, and its changes are merged in here.
Versions up to 0.3.2 call themselves MCRS.

Besides the points above, Terp adds to MCRS v0.3.2:

* Adverts with an invalid signature are not repeated.
* A repeater doesn't repeat its own messages or those addressed to it.
* Neighbours answer a discovery request at different moments, and only so often.

## Help out

Changes go into `develop`; `main` follows the original. Read [CONTRIBUTING.md](CONTRIBUTING.md)
for the workflow and [ARCHITECTURE.md](ARCHITECTURE.md) for how the code is laid out.

Codex helped to write some, but not all, of the original code. Thanks to the
[coreprotocol.org](https://coreprotocol.org) team, whose documentation made this possible.

## Stars

<a href="https://www.star-history.com/#borrowcheckmate/terp&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=borrowcheckmate/terp&type=Date&theme=dark">
    <img src="https://api.star-history.com/svg?repos=borrowcheckmate/terp&type=Date" width="640" alt="Line chart of the GitHub stars of Terp over time">
  </picture>
</a>

## Licence

MIT. Copyright © 2026 Neil Alexander, who wrote [MCRS](https://github.com/neilalexander/mcrs), and
borrowcheckmate, for the changes in Terp. The VL53L0X driver holds settings from ST's API, under
[its licence](crates/terp-i2c-sensors/LICENSE-ST).
