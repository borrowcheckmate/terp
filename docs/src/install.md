# Install and update

> Installing can erase what is on the board, including the private key. If it already is a repeater, [make a backup](switch.md) first.

## Get the firmware

Download the file for your board from the newest [release](https://github.com/borrowcheckmate/terp/releases). The [development build](https://github.com/borrowcheckmate/terp/releases/tag/development) there has the newest code, and is made again after every change.

To put your name, password and regions in the file before you install it, use the [setup page](setup.md): pick your device there, and it gets the newest development build itself. In Chrome or Edge on a computer it can also install the `-merged.bin` and `-dfu-ota.zip` files over USB.

| File | Use |
| --- | --- |
| `…-merged.bin` | First install on a Heltec V3, V4 or WSL3 |
| `…-upgrade.bin` | Update one of those over Wi-Fi, from the [setup page](setup.md) or the repeater's own page, or [switch from the official firmware](switch.md#through-the-official-update-page) over Wi-Fi |
| `….uf2` | Install or update an nRF board over USB: RAK4631, Solar P1 and P1 Pro, XIAO nRF52840, T096 |
| `…-dfu-ota.zip` | Install or update an nRF board over USB from the [setup page](setup.md), or update it over Bluetooth |
| `terp-licences.txt` | The licences of the software in these files |

Use only the file for your own board.

## Heltec V3, V4 and WSL3

With [espflash](https://github.com/esp-rs/espflash) installed and the board connected over USB:

```sh
espflash write-bin 0x0 terp-heltec-v3-<version>-merged.bin
```

This image only writes the first part of the memory, where the firmware goes. **Settings stay**: those of Terp, or those of the official firmware, which Terp then [takes over](switch.md). To update a Terp repeater without USB, use the `-upgrade.bin` image:

1. Run `ota start`. The repeater serves a page on your Wi-Fi network, and answers with its address, such as `http://192.168.4.1/`. Without Wi-Fi settings it makes its own network, with address `192.168.4.1`.
2. Send the `-upgrade.bin` file to that address. Either open the address in a browser and upload the file there, or let the [setup page](setup.md) send it: pick your device and the file for an update, and use "Update over Wi-Fi" below the finished file.

Sending from the setup page works in Chrome or Edge on a computer, from version 142, after you choose "Allow" when the browser asks. It doesn't work in other browsers, or when the repeater runs an older Terp: then use the repeater's own page. It has not been tried on a real board.

### Erase everything

This removes all settings and private keys, also those of the official firmware. [Make a backup](switch.md) first. Then run this, and install the `-merged.bin` image again:

```sh
espflash erase-flash
```

## nRF boards

1. Connect the board over USB and put it in its update mode:
   - If it runs Terp, run `ota start usb`.
   - Otherwise, or when that doesn't work, press its reset button twice, quickly.
2. It shows up as a USB drive. Copy the `.uf2` file to it. The board restarts by itself.

To update over Bluetooth, run `ota start` and send the `.zip` file with [`terp update --bluetooth`](commands.md#from-the-command-line) or the nRF Device Firmware Update app. This needs the [OTAFIX bootloader](https://github.com/oltaco/Adafruit_nRF52_Bootloader_OTAFIX). The repeater stops working until the update is done, so have a way to reach the board in case it fails.

On nRF boards, new firmware that keeps failing goes to that Bluetooth update mode by itself: after three crashes in a row, or after one hang that the watchdog ends. There it repeats nothing, and waits without a time limit for firmware sent from nearby. Once it has run for five minutes, or restarted because you asked, it never does this again and only restarts. This was tested on a RAK4631 with the OTAFIX bootloader, with firmware that crashes and firmware that hangs on purpose. The other boards have not run it.

Updating to a newer version of Terp keeps the settings. An older version, or [MCRS](https://github.com/neilalexander/mcrs) where Terp started, can't read them.

## A repeater out of reach

`terp nearby` reads a repeater over the mesh through your companion radio, and saves its settings on your computer before an update. Within Bluetooth reach of an nRF board it also installs the update. Install [`terp`](commands.md#from-the-command-line) first.

To update without options to know, or to see how a repeater is doing, run `terp` on its own:

```sh
terp
```

It opens one screen per step: choose your companion radio, choose the repeater (type to filter), type its admin password, and choose "Status" or "Update". "Status" shows [how the repeater is doing](install.md#how-a-repeater-is-doing) and works from anywhere on the mesh; "Refresh" asks again and "Details" asks more. "Update" needs Bluetooth reach of the repeater. After it has read the repeater, confirm with "Update". It takes the newest firmware for the board, updates it over Bluetooth and checks it as `nearby --firmware` does, with the settings saved in the current folder. When the new firmware runs but some settings differ, it says so and lists them. When the firmware is installed but the repeater can't be read, it says "Installed, but not checked": look for the repeater in the MeshCore app, or choose "Check again", which connects, logs in and compares without sending anything. When you close it, everything it was told on the way is printed in the terminal, such as why a transfer failed. Arrow keys and Enter or the mouse choose, and Esc goes back. Once the update has started, Esc and Ctrl-C ask before they stop it. Close the MeshCore app first, and keep it closed until the update is done. To install a file instead, run `terp tui --firmware terp-rak4631-<version>-dfu-ota.zip`. It needs the companion on Bluetooth. The update from Dutch MeshCore has run on a RAK4631 through a Bluetooth companion, except the check after the restart. Connecting to the companion again, "Installed, but not checked", "Check again" and the printed log have only run against a simulation.

`terp nearby` does the same from one command, and can also only read:

```sh
terp nearby "Tower"
```

It reaches the companion over Bluetooth; pair this computer with it first, with the companion's PIN. Instead, use `--ble <name>` for one companion among several, use `--serial <port>` for a companion on USB, or `--tcp <host>:<port>` for one on the network. Close the MeshCore app first, as the companion takes one connection at a time. Name the repeater as it appears in the app, or give the start of its public key when two have the same name.

It asks the admin password and doesn't keep it. Reading takes a few minutes, as it asks about sixty questions, and asks again when an answer gets lost. It shows the board, version, public key and battery, and writes the settings as `set` commands to a file in the current folder, or in `--out <folder>`. It copies every setting the repeater answers to, including Terp's filters (`filter malformed`, `age`, `rate`, `watch` and `block`; not those of Dutch MeshCore, which you set again yourself), `dc.gate` and `radio.preamble`, but not passwords or other secrets, nor `mqtt.*`, `acl` and `region`. The console takes the whole file back; the setup page only the `set` lines it knows, not the `filter` lines. A wrong password gets no answer from the repeater, just like one out of reach. Messages that reach the companion meanwhile are shown in the terminal, not in the app.

To update an nRF board, add the `-dfu-ota.zip` for that board, with the name it was downloaded with, and run it within Bluetooth reach of the repeater:

```sh
terp nearby "Tower" --firmware terp-rak4631-<version>-dfu-ota.zip
```

After the settings are saved it sends `ota start`, or `start ota` on the official firmware, finds the board's bootloader over Bluetooth and sends the file. It sends a broken-off transfer again, with at most five tries. Then it logs in again, connecting to the companion again if that connection got lost meanwhile, and checks the version, the public key and the settings. After the official firmware or Dutch MeshCore it compares only the settings that both have. When it can't reach the companion or the repeater after a few tries, it says that the firmware is installed but not checked: look for the repeater in the app, or run it with `--status`. Heltec boards are not updated this way: use [Wi-Fi](install.md#heltec-v3-v4-and-wsl3).

It stops before `ota start` when the file is damaged or for another board, the battery is under 3.6 V, Bluetooth doesn't work, or another board nearby already waits for an update. It also stops when two boards wait and it can't tell which is the repeater: the official firmware gives its Bluetooth address, Terp doesn't yet, and macOS doesn't show addresses at all. A board that stops in its bootloader, or waits after `start ota`, waits for the file: send it with `terp update --bluetooth`, the nRF Device Firmware Update app, or over USB. The bootloader should be [OTAFIX](https://github.com/oltaco/Adafruit_nRF52_Bootloader_OTAFIX), which waits again after a failed transfer; it warns when it can't tell. The update from Dutch MeshCore has run on a RAK4631 through a Bluetooth companion. So has the check after the restart, with the connection to the companion lost during the transfer.

### How a repeater is doing

To check a repeater that is up, without saving or changing anything:

```sh
terp nearby "Tower" --status
```

It logs in with the admin password and shows the version, uptime, battery, noise floor, the signal of the last packet, how many packets were received and sent, duplicates, receive errors, the send queue, and the airtime, also as a share of the uptime. Older firmware sends fewer numbers, and those are left out.

When something seems wrong, or to ask for help, add `--details`, and copy what it prints:

```sh
terp nearby "Tower" --status --details
```

On Terp it asks the [self-test](commands.md#testing-on-a-usb-cable), what Terp did since it started, the neighbours, the battery and duty cycle gates, the room and the clock, and shows each answer under its heading. What Terp did looks like this:

```text
Passed on
  500 flooded
  67 with a known route
  not: 340 past the hop limit
  not: 12 from a region it doesn't serve
Delivery
  sent again: 9 flooded, 1 of those arrived then (11%)
  left out: 30 the neighbours already had
Filtered
  4 direct messages over the limit
Adverts refused
  5 of nodes that sent too many
```

"Arrived" means that the repeater heard the next one pass it on. It can't tell whether a message it filtered was spam. An older Terp doesn't count what it passed on, and leaves that out.

The official firmware and Dutch MeshCore are asked for the neighbours and the clock. The neighbours come newest heard first, each with its name, or the start of its key when your companion doesn't know it, how long ago it was heard and the SNR. The text names your repeater's neighbours, so look through it before you post it.

Nothing is asked until you ask, and no history is kept. Status and Details have run on a RAK4631 with Terp through a Bluetooth companion. Details of other firmware, and "Passed on", have not run on a board.

## First settings

Open a serial terminal on the USB port, or log in from the MeshCore app with the password `meshcore`. Then set at least a password and a name:

```text
set password <password>
set name <name>
```

The password can have at most 15 characters, because the app can't send more. A letter with an accent counts as two.

In the Netherlands, also add the regions of your place. Look them up with a [region tool](https://meshcore.envoyage.io/regions/) and paste the commands. Until then the repeater only passes on messages for `eu`, `bx` and `nl`.

Outside the Netherlands, [choose the settings of your own mesh](settings.md#another-country-or-mesh) first, or the repeater may hear nobody. See [Settings](settings.md) for the rest.
