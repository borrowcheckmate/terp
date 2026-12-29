# Terp

**MeshCore repeater firmware that gets more messages through, holds back spam, and updates without a ladder.**

A repeater is a radio that passes messages on, so that they reach further. Terp replaces the
official firmware on yours and takes over its key and most settings. It works together with official
repeaters and the MeshCore apps.

**[Get started](docs/src/start.md)** · [Switch from the official firmware](docs/src/switch.md) ·
[Setup page](https://borrowcheckmate.github.io/terp/setup.html) · [Settings](CONFIG.md) ·
[Problems](docs/src/problems.md)

<p align="center">
  <a href="https://borrowcheckmate.github.io/terp/tools/mesh-viewer.html"><img src="docs/src/mesh.svg" width="640" alt="Animation of one message spreading through twelve simulated repeaters"></a>
</p>
<p align="center"><em>One message crossing twelve repeaters, recorded from the real firmware code.</em>
<a href="https://borrowcheckmate.github.io/terp/tools/mesh-viewer.html"><strong>▶ Play it in your browser</strong></a></p>

## Why Terp

* **More messages arrive.** Terp listens whether the next repeater passed a message on, and sends
  it again if not. Over 9 hops, 79% of the direct messages arrive on the first try, against 35%
  with the official firmware. In a busy village full of repeaters it leaves out what the neighbours
  already have, and 84% arrives against 56%.
* **Spam doesn't take over.** Terp doesn't pass on old messages that someone recorded and sends
  again, junk on public channels, or endless adverts of one node. Under such spam nearly all
  real messages still arrive, against a third to two thirds with the official firmware. The Public
  channel, where much of the spam is, isn't passed on at all until you
  [allow it](CONFIG.md#group-messages-on-public-channels).
* **A room server on the same board.** Your repeater can also keep a group's messages for those who
  were away. With the official firmware that takes a second device. It keeps its posts when it
  restarts, and is off until you [turn it on](CONFIG.md#room-server).
* **Updates and check-ups without a ladder.** The `terp` tool shows over the mesh how your repeater
  is doing: battery, noise, traffic and a self-test. On nRF boards it also sends new firmware over
  Bluetooth, and checks that the key and settings are still the same.
* **It gets itself going again.** A stuck radio is restarted, and a power cut while saving doesn't
  cost you the settings. On nRF boards, new firmware that keeps crashing stops and waits
  for another one over Bluetooth.
* **Set up in a form.** The [setup page](https://borrowcheckmate.github.io/terp/setup.html) puts your
  name, password and radio settings in the firmware file, suggests the regions for your place in the
  Netherlands, and installs it from Chrome or Edge.
* **Every change is tested on a whole mesh.** Complete repeaters run together on a simulated radio
  channel, next to the real code of the official firmware.

The percentages come from that simulation, not from radios.

Also on board:

* **For solar and batteries:** [stop repeating or sleep](CONFIG.md#low-voltage) when the battery is
  low, and [let the radio sleep between listens](CONFIG.md#a-radio-that-sleeps). Off by default.
* **Your own region first:** when it's busy, [pass on only that](CONFIG.md#when-the-repeater-is-busy).
  Off by default.
* **Sensors and GPS** on the RAK4631, in the telemetry of the MeshCore app. Not tried with real
  sensors yet.
* **The right time** after a restart, taken from the mesh.
* **A password for guests**, if not everyone may see the status and neighbours.
* **Telnet and [MQTT](CONFIG.md#mqtt)** over Wi-Fi, on Heltec V3, V4 and WSL3.
* **Settings for the Dutch mesh** from the start. [Elsewhere you change them](CONFIG.md#another-country-or-mesh).

## Next to the official firmware

<p align="center">
  <img src="docs/src/performance.svg" width="720" alt="Bar chart of the messages that arrive with both firmwares. The numbers are in the table linked below.">
</p>
<p align="center"><a href="docs/src/performance.md">The numbers</a> ·
<a href="docs/src/simulated-mesh.md">How they are measured</a> ·
<a href="docs/src/switch.md#what-is-different">All differences</a></p>

In normal traffic both do equally well. Terp makes the difference with weak links, many repeaters
close together, and spam.

**When the official firmware is the better choice:** it runs on many more boards, supports more
sensors, is widely used, and passes on the Public channel from the start. Neither can stop junk on
a channel that the repeater has no key for, as it looks like real messages.

## Boards

| Board | With Terp |
| --- | --- |
| RAK4631 | **Works** on a real mesh, for 31 hours in a row: [what was tested](https://github.com/borrowcheckmate/terp/issues/112) |
| Seeed Solar P1 Pro | **Works** on a real mesh since 27 December 2026, so not tested for long |
| Heltec V3, V4.3 and T096, Seeed Solar P1, Seeed XIAO nRF52840 | Not tested. MCRS, which Terp comes from, reports that it works on them |
| Heltec WSL3, other revisions of the Heltec V4 | Not tested |

> [!WARNING]
> Terp is new and little used. Keep a USB cable at hand, and try it first on a repeater that you
> can reach.

## Install

1. [Make a backup](docs/src/switch.md) if the board already is a repeater.
2. [Get the firmware and install it](docs/src/install.md).
3. Set a name and a password. Until you do, the password is `meshcore`.

After that you manage it from the MeshCore app, over USB, or with
[`terp` on your computer](docs/src/commands.md#from-the-command-line). There is no download of that
tool yet: you build it with Rust.

## About the project

Terp started as a fork of [MCRS](https://github.com/neilalexander/mcrs) by Neil Alexander, who wrote
most of the code. It is its own project now, with its own versions from 0.1.0. Codex helped to write
some of the original code. Thanks to the [coreprotocol.org](https://coreprotocol.org) team, whose
documentation made this possible.

Want to help? Start with [CONTRIBUTING.md](CONTRIBUTING.md). [ARCHITECTURE.md](ARCHITECTURE.md)
explains the code. Changes go into `develop`.

MIT licence. Copyright © 2026 Neil Alexander, and borrowcheckmate for the changes in Terp. The VL53L0X
driver holds settings from ST's API, under [its licence](crates/terp-i2c-sensors/LICENSE-ST).
