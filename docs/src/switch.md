# Switch from the official firmware

Your repeater has a private key, which is its identity. Without that key it comes back as a new node.

- **nRF boards** (RAK4631, Solar P1 and P1 Pro, XIAO nRF52840, T096) take over the key and the settings at the first start of Terp.
- **Heltec V3, V4 and WSL3** do the same, in one of two ways. Install the `-merged.bin` file over USB **without erasing the flash first**: do not choose "erase" in a flash tool. Or, without opening the case, [use the update page of the official firmware](switch.md#through-the-official-update-page).

On a RAK4631 this has been tested over USB, from the official firmware and from the Dutch MeshCore one, and from Dutch MeshCore over the air with [`terp nearby`](install.md#a-repeater-out-of-reach). A Solar P1 Pro went from Dutch MeshCore to Terp over the air too. The other boards have only been tested in simulation.

If Terp was installed over USB on a Heltec board before, its settings from then are still there, and Terp uses those instead of the official ones. To take over the official ones, remove them first:

```sh
espflash erase-region 0x620000 0x40000
```

Not everything can be taken over. The list below shows what is kept and what is not. After switching, check the settings with `export config`.

So always make a backup first. You need a USB cable and a computer.

## What is different

| | Official 1.19.0 | Terp |
| --- | --- | --- |
| A routed packet the next repeater didn't pass on | Lost | Sent again, up to 3 times |
| Floods the neighbours already have | Repeated | Left out when a lot is on the air |
| Packets remembered, against replays | 160 | 1024 to 2048 |
| The Public channel | Repeated | Not repeated, unless you [allow it](settings.md#group-messages-on-public-channels) |
| Junk on the Public and hashtag channels | Repeated | Dropped |
| Adverts of one node | Repeated | 3, then one an hour |
| Flooded direct messages | No limit | 20 a minute, 5 while busy |
| Sheds floods of other regions while busy | No | Optional, `dc.gate`, off by default |
| Checks that the channel is free before sending | Off by default | On |
| Radio that fails | Halts if it fails to start | Retries and resets it, the watchdog reboots as a last resort |
| Power cut while saving settings | Can lose them | Keeps the previous ones |
| Room server | On a device of its own | Next to the repeater, off by default |
| Telnet and MQTT reports over Wi-Fi | No | On Heltec boards |
| Boards | Many | 7 |
| Sensors | Many, and GPS | Temperature of the chip; on the RAK4631 also the I²C sensors of the official firmware and a RAK12500 or serial GPS |
| In use | Widely | Little |

What this does to the messages that arrive is on the [simulated mesh](simulated-mesh.md) page.

## What is taken over

Kept, when the value fits what Terp allows:

| Setting | Notes |
|---|---|
| Private key | The identity. It must match its public key |
| Node name | Up to 31 characters. A name with any of `[ ] \ : , ? *` is not kept |
| Admin password | Up to 64 characters |
| Read-only and guest password | |
| Owner info | Up to 119 characters. A `\|` becomes a new line |
| Radio: frequency, bandwidth, spreading factor, coding rate, TX power, RX gain | A value Terp does not accept is left out |
| Location | Only if the official firmware shares it, and it is not 0 |
| Repeat on or off | |
| Hop limits for floods, unscoped and adverts | Above 63 becomes 63 |
| Loop detection, path hash mode, multi-acks | |
| Advert interval | Under 60 minutes becomes 60 |
| Flood advert interval | |
| Airtime limit | Turned into a percentage |
| Regions | Up to 32. Each one allowed or denied, and the default region |
| Admins and read-only contacts | On the access list. Read-write contacts become read-only, which gives them the same rights on a repeater |

Not kept. Set these again if you need them:

- Contacts with the guest role.
- The hop limit for messages with a region, when it is lower than 63. Terp has no setting for it.
- The GPS period, when GPS was on. GPS itself stays on, but Terp only drives one on a RAK4631.
- Power saving, when it was on.
- The location, when the official firmware did not share it.
- The airtime limit, when it is the official default of 50%. Terp uses its own default.
- Everything else. Terp does not read other official settings.

If one value is outside what Terp allows, only that setting is left out and Terp uses its own default.

When files are damaged or missing:

- **The key file is damaged, or does not match its public key:** nothing is kept. Terp starts with a new identity, and the repeater comes back as a new node. On nRF boards this also erases the official firmware's files.
- **`prefs.json` is damaged or cut off:** the settings before the damage are kept. The rest are not.
- **`prefs.json` is missing:** the settings of an older firmware are read instead. They are fewer.
- **The regions or contacts file cannot be read:** its settings are not kept.
- **A region name is damaged:** that region is left out. The others are kept.
- **There are more regions or admins than fit:** the extra ones are left out. The settings have room for about 4 KB.

A power cut during the switch does not lose the settings. On nRF boards the official files are kept until Terp has saved them. On Heltec boards Terp only reads them, and they stay on the board.

Terp writes the list of what was not kept to its debug log, not to the console. Check the result with `export config` and your backup.

## Through the official update page

For Heltec V3, V4 and WSL3. **This has never been tried on a real board.** Do it only if you can still reach the board with a USB cable when it fails.

1. Make a backup, [by hand](switch.md#by-hand) or [with the migration page](switch.md#with-the-migration-page).
2. [Get the `-upgrade.bin` file](install.md#get-the-firmware) for your board. Not the `-merged.bin` file, and not the file of another board.
3. Send `start ota` to the repeater. Join the Wi-Fi network `MeshCore-OTA` and open `http://192.168.4.1/update`.
4. Choose **Firmware**, never "Filesystem": that erases your key and settings. Upload the file.
5. Leave the power on for at least six minutes. Terp then confirms that it works. If it crashes or loses power before that, the board goes back to the official firmware, and you can try again.
6. Check that the public key is the one of your backup, and check the settings with `export config`.

If the repeater does not come back, connect it over USB and install the `-merged.bin` file without erasing, or the official firmware.

This way the partitions of the official firmware stay. Terp keeps its settings in the one for crash dumps, and later updates through [its own update page](install.md#heltec-v3-v4-and-wsl3) keep them. Two things to know:

- If you later install the `-merged.bin` file, the settings you made in Terp are lost. Terp takes over the official ones again.
- If you go back to the official firmware and then use this page again, Terp finds its old settings and uses those. To prevent that, remove them over USB first: `espflash erase-region 0x7F0000 0x10000` on a V3 or WSL3, `espflash erase-region 0xFF0000 0x10000` on a V4.

## With the migration page

The [migration page](https://borrowcheckmate.github.io/terp/tools/migrate-repeater.html) reads the settings over USB, installs Terp from the same page, and applies the backup. Open it in Chrome or Edge. **This has never been tried on a real board.**

1. Connect the repeater while it still runs the official firmware, read its settings and download the backup (or keep it in the browser).
2. In the same page, pick your board and install Terp. It does not erase the flash, so Terp takes over the official settings at its first start.
3. Connect the repeater again; the port may have changed. The page says whether the identity is the same and which settings differ. It does not compare regions and admins: check those yourself.
4. If something is missing, fill in an admin password and apply the backup. With another identity, that also sets the private key.

If the page was opened from a local copy and has no list of published firmware, it says so and links to the [installation instructions](install.md); install by hand and use the page to read, check and apply.

The page keeps nothing in the browser unless you turn on "Keep the backup in this browser". Then anyone who uses that browser can read it, with the private key. Press "Forget stored backup" when you are done. It does not write to or install on the repeater before the backup is downloaded or kept.

To go back to the official firmware later, install it again and give it the backup with `set prv.key`.

On nRF boards, a new Terp that keeps crashing [goes to Bluetooth update mode](install.md#nrf-boards), where you can send the official firmware from nearby.

## With the desktop app

[`terp-desktop`](commands.md#in-a-window) and `terp switch <board>` do it in one go over USB, without a browser. `terp switch` has been tested on a RAK4631 with official v1.19.0. **It has never been tried on a Heltec board.**

1. They read the key and settings, and save them as `terp-backup-….json` in your own folder. The file holds the private key: keep it, and show it to nobody.
2. They install Terp, without erasing the flash.
3. They compare the key and the settings with the backup, and name what differs. They don't compare regions and admins: check those yourself.

Choose the right board: a WSL3 calls itself a V3 under the official firmware. The migration page can read the backup file, to set what is missing.

## By hand

While the official firmware is still on it, run these in a serial terminal and keep the answers:

```text
get prv.key
get name
get radio
get tx
get lat
get lon
```

The first start of Terp takes these over, so you only need the steps below for a value that was not kept (see the list above), or when the flash was erased. Set the key and restart. Then set the rest.

```text
set prv.key <the 128 characters>
reboot
```

## Keep in mind

- Anyone with the private key can pretend to be your repeater. Keep the backup private.
- Never run two repeaters with the same key at once.
- To go back, install the official firmware and give it the same key with `set prv.key`.
- On Heltec boards the official firmware's files, with the key, stay on the board, also after `erase config`. Before you give a board away, [erase the whole flash](install.md#erase-everything).
