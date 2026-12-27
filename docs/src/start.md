# Start here

Terp is a firmware for MeshCore repeaters: radios that pass messages on, so that they reach further. It works together with the official MeshCore firmware and apps.

**[Set up a repeater](setup.md)**: fill in a form and get a firmware file with your settings in it.

![One message spreading through twelve simulated repeaters](mesh.svg)

## Boards

| Board | State |
| --- | --- |
| Heltec V3 | Tested |
| Heltec V4 | V4.3 tested, other revisions not |
| Heltec WSL3 | Not tested |
| Heltec T096 | Tested |
| RAK4631 | Tested |
| Seeed Solar P1 | Tested |
| Seeed Solar P1 Pro | Runs Terp since 27 December 2026. The same board as the P1, with a GPS that stays off |
| Seeed XIAO nRF52840 | Tested |

With Terp itself only the RAK4631 and the Solar P1 Pro have run on a real mesh: [what ran on the RAK4631 and what didn't](https://github.com/borrowcheckmate/terp/issues/112). For the other boards "Tested" is what the original project, [neilalexander/mcrs](https://github.com/neilalexander/mcrs), reports.

## Before you begin

- Connect the antenna before the board gets power. Sending without one can damage the radio.
- The defaults fit the Dutch mesh: 869.618 MHz, bandwidth 62.5 kHz, spreading factor 7 and coding rate 4/5, at 14 dBm and a 10% duty cycle. Elsewhere, check what your local mesh uses and what is allowed where you live, and [change the settings](settings.md#another-country-or-mesh).
- Replacing the official firmware? Read [Switch from the official firmware](switch.md) first, or you lose the identity of your repeater.

Then go to [Install and update](install.md).
