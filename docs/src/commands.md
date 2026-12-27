# Everyday commands

Run these over USB or Telnet, or log in from the MeshCore app with the admin password. Without that password, the app can only use `status` and `neighbours`. That also holds for a [read-only password](settings.md).

| Command | What it does |
| --- | --- |
| `status` | How the repeater is doing |
| `ver` | Firmware name and version |
| `board` | Type of board |
| `get bootloader.ver` | Version of the bootloader, on nRF boards |
| `identity` | Public key, name and location |
| `neighbours` | Repeaters it heard directly |
| `discover.neighbours` | Asks the repeaters around to answer |
| `advert` | Announces itself to the whole mesh |
| `advert.zerohop` | Announces itself only to who hears it directly |
| `room.post <text>` | Posts in the [room](settings.md#room-server) on this board, as the room itself |
| `clock` | Current time, in seconds since 1970, and whether it comes from the [mesh](settings.md#device) |
| `clock sync` | Takes over the time of the app. Only works from the app, and only forward |
| `export config` | Shows the settings without secrets, only over USB or Telnet. `export config all` includes the secrets |
| `reboot` | Restarts |
| `ota start`, `ota stop` | Starts or stops taking a [firmware update](install.md) over Bluetooth (nRF boards) or Wi-Fi |
| `ota start usb` | Restarts an nRF board into the [update mode for USB](install.md#nrf-boards). Only over USB or Telnet |
| `ota status` | How the update stands |
| `hibernate <minutes>` | Sleeps for 1 to 44640 minutes. You can't reach it until then |
| `erase config` | **Erases all settings and the private key,** and restarts as a new node |

## From the command line

`terp` runs these commands from a terminal on a repeater on a USB cable, with Terp or the official firmware:

```sh
terp status                # firmware, key, self-test and status
terp settings              # the most used settings
terp set repeat off        # change one
terp run neighbours        # any command
terp console               # type commands one by one
terp firmware              # download the newest firmware for all boards
terp update                # install the newest on an nRF board, or name a file
terp update --bluetooth    # the same over Bluetooth
terp switch rak4631        # from the official firmware to Terp, with a backup
terp nearby "Tower"        # read a repeater over the mesh, through a companion
terp nearby "Tower" --status   # only how it is doing; --details for more
terp                       # status and updates over the air, one screen at a time
```

`update` restarts the board into its update mode, sends the firmware, and checks afterwards that the public key and all settings are as before. If the transfer breaks off, the board waits in update mode, and running it again with the name of the file finishes the job, without the comparison.

`switch` is for a repeater with the official firmware: see [With the desktop app](switch.md#with-the-desktop-app). `update` refuses that one, as it makes no backup.

Without a file, `update` asks the board what it is and takes the newest development build from this website. `terp firmware` downloads that build for every board and shows the folder it is in, with one version of each file. When there is no internet, `update` uses what was downloaded before. It refuses a file for another board.

With `--bluetooth` the firmware goes over Bluetooth, to an nRF board with the OTAFIX bootloader. With a USB cable `terp` sends `ota start` over it and checks the key and settings afterwards. Without one, log in to the repeater from the MeshCore app, send `ota start`, and run `terp update --bluetooth` with the file's name near it. On macOS, allow the terminal to use Bluetooth when it asks.

`nearby` reaches a repeater out of reach of a cable, through your companion radio, and `terp` without a command (or `terp tui`) does its status and update on screens: see [A repeater out of reach](install.md#a-repeater-out-of-reach). Without a terminal, `terp` alone prints its help.

`status` ends with exit status 1 when a part of the self-test failed, so a script can check a repeater. With more than one USB port, add `--port` and the port that `terp ports` lists.

There is no download yet. With [Rust](https://rustup.rs) installed, put it in place from a copy of this repository with:

```sh
cargo install --path crates/terp-cli
```

## In a window

`terp-desktop` does the same in a window, on macOS, Windows and Linux: read a repeater on a USB cable with its self-test, change the settings that owners change most, download the firmware for all boards, and update an nRF board over USB or Bluetooth, also without internet. It asks before an update, and compares the key and settings afterwards. Reaching a repeater through a companion radio is only in `terp` in the terminal.

Under "New board" it installs Terp on any board on a USB cable, Heltec boards too, with your name, password, place, power, regions and Wi-Fi filled in. It takes the newest firmware, or the file you name: a `-dfu-ota.zip` for an nRF board, a `-merged.bin` for a Heltec. It refuses a port or flash size of another board. Settings that Terp saved on the board earlier win over the form; the app says so when it finds them. "Switch from the official firmware" does what `terp switch` does. MQTT, Telnet, the room and pasted region commands are only on the [setup page](setup.md). Neither has been tried on a board yet.

There is no download of it yet either. Start it from a copy of this repository:

```sh
cd crates/terp-desktop
cargo run --release
```

`cargo xtask app`, from the top of the repository, makes one file of it for the system you are on, in `dist/`.

## Testing on a USB cable

`trace` and `test rx` work only on the USB console. Over the radio and over Telnet they are refused, so nobody away from the board can watch its traffic or try packets on it. `selftest` also works over Telnet and, for an admin, from the MeshCore app; there it answers in one line, `OK` or `WARN` with the short reasons, for example `WARN radio recovered 3x, sensors: none`.

| Command | What it does |
| --- | --- |
| `selftest` | Over USB and Telnet, one line each, OK or WARN with why: radio started, failed starts and resets after receive errors, noise floor, the last packet heard, sensor readings, settings in flash read back, battery, uptime, firmware, and how full the inbound, outbound and console queues are |
| `trace on`, `trace off`, `trace` | While on, a line for each received packet: seconds since the start, RSSI and SNR, route and payload, the start of its hash, and what the repeater did: `forward in … ms`, `drop:` with the reason the forwarding rules give (the spam filters also count it in `stats-filter` and `stats-adverts`), `not forwarded:` with why, such as a hop limit, or `for this node`. Lines the console can't take at once are left out and counted, never waited for. Off at every start |
| `test rx <hex> [snr]` | Takes a packet in hex, as if heard with that SNR in whole dB (0 if left out), and says what the repeater would do with it and why. It sends and queues nothing, and doesn't change the seen packets, the advert, direct message and busy limits, the counters or the neighbours, so the real copy of the packet is still handled as new. It doesn't answer a packet for this node either |

`trace` lines start with `| trace`, like the other diagnostics, for example `| trace 812.034 rssi -97 snr 6.25 Flood/Advert 1a2b3c4d: drop: old or too frequent advert`.
