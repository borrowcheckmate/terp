# Architecture

The repeater's logic knows nothing about the board it runs on. A board file wires up the hardware and hands it to `Repeater`, so the same code runs on every board and in the tests.

```
crates/
  terp-protocol/     MeshCore packets: encoding and decoding
  terp-repeater/     the repeater itself, independent of hardware
  terp-sx1262/       radio driver
  terp-ssd1306/      display driver
  terp-i2c-sensors/  environment sensors on I²C
  terp-nrf52840/     the nRF52840 chip; own target, outside the workspace
  terp-esp32/        the ESP32-S3 chip; own target, outside the workspace
  terp-cli/          `terp`, the command line for owners; own workspace
  terp-desktop/      the same in a window; own workspace
  xtask/             `cargo xtask`: builds the firmware files, runs the comparisons
boards/              one file per board: pins, radio settings, USB
profiles/            settings per country or use, built in or chosen at build time
fuzz/                fuzzing of the protocol decoder
tools/               setup, migration and update pages, the nearby update, the mesh viewer
docs/                the documentation website
```

## protocol

`terp-protocol` decodes and encodes packets, paths and payloads. It checks advert signatures, but has no I/O, clock or private keys. `fuzz/` fuzzes its decoder.

## repeater

`terp-repeater` is `no_std`. `platform/` holds the traits a board implements: `Platform` (clock, random numbers, reboot, updates), `Radio`, `Storage`, `StatusDisplay`, `Battery`, `Sensors` and `Led`. Most have a `No*` type for boards without that device.

`Repeater::run` polls all tasks in one future on one thread. A task that blocks stops all of them, including the radio:

| Task | Module in `app/` |
| --- | --- |
| Send, receive, channel checks, duty cycle | `mod.rs`, `radio_loop` |
| Handle received packets | `mod.rs`, `handler_loop` |
| Local console | `cli.rs` |
| Scheduled adverts and sensor readings | `periodic.rs` |
| Send posts to the room's members | `room.rs` |
| Screen and button | `ui.rs` |
| Battery, `bat.gate` and low-voltage sleep | `battery.rs` |

`AppContext` in `app/mod.rs` is the state they share: configuration, queues, seen packets, neighbours and counters.

Seen packets are the signatures of the last packets a repeater repeated or sent, so that it doesn't repeat one again. Only newer ones push them out, never time. Their memory is taken once at the start, and each platform's `MemoryProfile` says how many it holds.

A node may have 3 flooded adverts repeated, then one an hour. Its adverts count after their signature was checked, and each only once. Its advert also has to be newer than its last one, until 24 hours after its allowance is full again. Refused adverts are dropped before their signature is checked, and counted once each for `stats-adverts`. With `advert.limit=count` they are only counted. `advert_limit.rs` remembers 512 nodes (8 KiB) by the first 8 bytes of their key. All other nodes share one limit, 240 at once and then 360 an hour, so that new keys don't help much. A full table forgets the node that is closest to its full allowance. The limit only affects forwarding.

With `clock.mesh`, a clock that nobody set takes its time from adverts, whose signature is checked first, at most 20 a minute. `mesh_clock.rs` keeps the newest time of the last 16 nodes for two days, by the uptime. When at least 5 of them, and more than half, are within 5 minutes of the middle one, the clock gets that time, and again when it is more than a minute off. NTP and `clock sync` always win.

Other modules in `app/`:

| Module | Purpose |
| --- | --- |
| `config.rs` | Settings, their text format and validation |
| `settings_block.rs` | Settings filled into a finished image |
| `store.rs`, `store/` | Settings in flash, and taking over those of earlier versions |
| `identity.rs`, `crypto.rs` | Keys, signatures and encrypted payloads |
| `remote.rs`, `acl.rs` | Remote logins, sessions and roles: 4 logins at once for each of guest, read-only and admin |
| `subscription.rs` | Telemetry that is sent when it changes. A subscription is part of a login, so it ends with it. While there is one, `periodic.rs` reads the sensors every minute |
| `discovery.rs`, `neighbours.rs` | Adverts, discovery and the neighbour list |
| `advert_limit.rs` | How often adverts are repeated |
| `mesh_clock.rs` | The time, from the adverts of others |
| `channel_filter.rs` | Malformed and old group texts on Public and watched hashtag channels |
| `direct_limit.rs` | How many flooded direct messages are repeated |
| `delivery.rs` | Sending routed packets again, and leaving out floods the neighbours already have |
| `regions.rs` | Regions and their flood rules |
| `room.rs`, `room/` | The room server: `handler.rs` answers packets, `members.rs` has who is logged in, `saved.rs` how they are kept in flash, `posts.rs` the last 32 posts |
| `radio_recovery.rs` | A failed radio start is retried after 1, 2, 4 … seconds, then once a minute; three receive errors in a row reset the chip. After ten failed starts or thirty errors in a row the radio stops reporting progress, so the watchdog reboots the board |
| `busy.rs` | Whether the repeater is busy, for `dc.gate`, `filter rate 02 auto` and `radio.preamble busy`, or quiet, for the wait on a busy channel |
| `ota_page.rs` | Who may use the update page a board serves over Wi-Fi: the `Origin` and `Host` decision, without allocation |
| `trace.rs`, `usb_test.rs` | `selftest`, in one line over the radio, and `trace` and `test rx`, only on the USB console. `test rx` runs the forwarding rules with `dry` set, which queues nothing and changes no state but the expiry of remote logins |
| `mqtt.rs`, `mqtt/` | Packet reporting, with the `mqtt` feature |

### A packet's way through

1. `radio_loop` receives it and puts it in the inbound queue.
2. `handler_loop` decodes it and answers it if it is for this node, or else for the room. The room has its own key, made from the repeater's private key by a one-way hash, whose first byte differs from the repeater's.
3. The forwarding rules drop it or accept it: seen before, hop limits, regions, loops, own floods, advert signatures and how often its node advertises. A group text that a public channel's key opens is dropped when it is malformed or, with `filter age`, old; it is then marked as seen, so that its copies count once. New flooded direct messages beyond `filter rate` are dropped and marked the same way. All senders share that limit, but messages with the same first repeater in their path can use at most 40% of it, and those straight from phones 20% while more than 20 of them a minute arrive. It keeps a few times, one for each of the last 16 first repeaters among them: when that part is full again. While the repeater is busy, `dc.gate` drops new floods of other regions than its default one, marked the same way, and `filter rate 02 auto` takes the strict limit.

Busy is the share of the last minute that the repeater transmitted, with what those two held back because it was busy, in six bins of 10 seconds: busy above `dc.gate.thresh`, quiet again below it minus `dc.gate.hyst`. The airtime it heard is shown, but doesn't count.
4. An accepted packet goes into the outbound queue with a random delay. For a flood that is up to 2.5 times its airtime, and less with a higher `tier`.
5. `radio_loop` sends it once the delay has passed, the duty cycle allows it and the channel is clear. While the channel is busy it tries again after a random 0.25 to 0.75 times the airtime. For a forwarded flood that is up to 2.25 times when the repeater sent at most 3% of the last minute, as long waits only pay off in quiet traffic. Of the packets whose delay has passed, the one with the fewest hops goes first. A forwarded flood waits at most 10 seconds, anything else 2 minutes.
6. With `direct.resend`, `delivery.rs` puts a routed packet back in the queue after it was sent, to go again about 3 airtimes later. Hearing the same packet with fewer hops left takes it out: a repeater further on has it. On the last hop only an answer does: a confirmation, or a packet from the receiver, straight from it or on a route that starts with this repeater. It isn't queued when the queue is half full.

   With `flood.resend` a flood goes back in the queue once, to go again about 8 airtimes later, if a neighbour that depends on this repeater wasn't heard with it yet. Hearing all of those in the paths of copies takes it out. Not when the repeater sent more than 6% of the last minute, and not for a neighbour that repeated less than about 30% of what it was waited for: that one may drop the region, or be too far away to hear.

With `flood.skip`, a forwarded flood that waits in the queue is taken out and marked as seen once two other repeaters were heard repeating it, while packets of others fill at least 25% of the last minute. Not when a neighbour that depends on this repeater wasn't among them. `delivery/dependents.rs` learns that from the paths of floods: of the last 32 repeaters heard, which share of their copies came through this one. One not heard for an hour no longer counts. Flooded direct messages are never skipped: `filter rate` looks at the airtime, and would take spam for quiet traffic.

Settings live in `profiles/defaults.conf`. A profile chosen at build time overrides them, and stored settings override both. Without a profile, a repeater that has no stored settings also gets the regions in `profiles/new-repeater.conf`.

Every image has a block of 4124 bytes that a tool can fill with settings in the same format, without a build of its own. `settings_block.rs` describes its layout; it is empty as built. It wins from all of the above and from the settings of the official firmware, but not from stored ones. A repeater without stored settings applies it at the start and saves the result in full, so a later image with an empty block keeps it. Takeover applies it before saving, and `erase config` brings it back. A block that names a region replaces the regions of `new-repeater.conf`. A damaged block, or one with a wrong or unknown setting or a private key, is ignored as a whole and reported on the console at every start.

`tools/firmware-settings.mjs` fills the block and reads it back, in the browser and in Node, without packages. It takes the released formats: the ESP32-S3 app and merged `.bin`, and the nRF52840 `.uf2` and DFU `.zip`. It corrects the checksums around the block, refuses damaged images and private keys, and returns a new image or an error.

`tools/setup.html` is a page that fills in that block from a form, for someone who builds nothing. `docs/src/setup.md` shows it inside the documentation. `tools/setup-ui.mjs` is its DOM code. The logic is in `tools/setup.mjs`, without DOM code: it turns the answers and pasted `region` and `set` commands into settings text, and refuses a file for another device than the chosen one. The page takes the device's firmware from `firmware/` on the same website, as listed in its `index.json`; without that list the owner chooses a file. The devices are `BOARDS` and `NRF_BOARDS` in `tools/install.mjs`, with their amplifiers. `tools/power.mjs` works out `radio.tx_power_dbm` from the power that should leave the board, and the radiated power against the legal limit; the sources of both are in the comments. It reads each country's settings from `profiles/` at run time, so it needs a web server that also serves that folder. It asks no other server for anything but the device pictures, which it links to the MeshCore flasher through jsDelivr, and stores nothing. `crates/terp-repeater/tests/setup_page.rs` gives the texts in `crates/terp-repeater/tests/setup-page/` to the firmware, and `tools/setup.test.mjs` keeps them equal to what the page makes.

For the Netherlands the page suggests the repeater's regions, from a place name or the location. `tools/nl-regions.mjs` computes them without DOM code, from the table in `tools/nl-places.mjs` and the city regions and the north group listed in it; nothing is looked up at run time. `cargo xtask nl-places` makes the table from PDOK, CBS and GeoNames data and holds the municipality and safety region codes that the sources don't give (`crates/xtask/src/nl.rs`). `cargo xtask nl-agreement` downloads the community's list to `target/` and fails when the computed province or city regions agree with it less than they did (`tools/nl-agreement.mjs`); CI doesn't run it.

Below the finished file, `tools/install-ui.mjs` installs a merged ESP32-S3 image or an nRF52840 DFU package over Web Serial, and says how to copy a `.uf2`. The steps are in `tools/install.mjs`, without DOM code and with the loader as an argument. It refuses another chip, or a flash size that is not the board's, writes only the image's own range at 0x0, never erases the whole flash, and has the loader compare the MD5. The loader is Espressif's `esptool-js` in `tools/vendor/esptool-js/`, unchanged, with its flasher stubs inside, and only loaded when someone installs. The tests run it against `tools/simulated-chip.mjs`, which answers the chip's serial protocol; no real board has run it.

The form can also change a repeater that already runs Terp. `tools/console.mjs`, without DOM code, turns the settings text into console commands, sends them over Web Serial, compares `export config all` with the text and restarts the board. It closes the port first; the firmware waits two seconds before a restart asked for on the console, because a port that vanishes while open can crash macOS. `tests/mesh/console.rs` types the commands on a simulated repeater; no real board has run it.

`tools/migrate-repeater.html` is the page for switching from the official firmware. It reads the repeater's settings over USB and keeps a backup, then installs the published file for the chosen board from `firmware/index.json` over USB, exactly as published and without erasing the flash, so that Terp takes over the official settings at its first start. Afterwards it connects again, compares what the repeater answers with the backup — same identity and settings, same identity with differing settings, or another identity — and applies what is missing. Nothing is installed or written before the backup is downloaded or kept. The logic without DOM is in `tools/switch.mjs`, with tests in `tools/switch.test.mjs`; the page has never been tried on a real board.

Below a finished `-upgrade.bin`, the same file also offers "Update over Wi-Fi": one button that sends the file to the update page the repeater serves after `ota start`. The steps are in `tools/wifi-update.mjs`, without DOM code and with `fetch` as an argument: it takes only a private IPv4 address, asks `/status` first and refuses an answer that is not from a Terp update page, sends the file to `/update`, and restarts the board through `/reboot` only after an accepted upload. Chrome and Edge from version 142 let the page reach a device on the local network after the owner allows it, with `fetch(url, { targetAddressSpace: 'local' })`; other browsers refuse, and then the file is downloaded and uploaded on the repeater's own page. Sending from the setup page has not been tried on a real board.

On nRF52840 the same steps send only the application to the serial DFU of the Adafruit bootloader, with `tools/dfu.mjs`, written after `adafruit-nrfutil`. A 1200 baud touch restarts firmware built on the Adafruit core into that mode, and ours answers it the same way, so a running repeater goes there without a double reset. When the firmware doesn't start, or `usb.console` is off, it still takes a double reset. The bootloader erases and writes only the pages of the image, which leaves our settings. It has no reply for a failed update: the port going away after the last message is the sign of success. The tests run against `tools/simulated-bootloader.mjs`; no real board has run it either.

`crates/terp-cli/src/firmware.rs` keeps the published firmware in the user's cache folder, one version of each file, so that `terp update` also works without internet. It reads the same `firmware/index.json` as the pages and downloads with `curl`.

`crates/terp-cli/src/nearby.rs` is `terp nearby`, which reads a repeater over the mesh through the owner's companion radio, over Bluetooth, USB or TCP. `companion.rs` speaks the companion protocol of the official firmware, as far as this needs it, and keeps pushes that come while it waits for an answer. It finds the repeater among the companion's contacts by name or the start of its public key, and stops when more than one matches. It asks the password, logs in, and needs admin rights. CLI commands get timestamps newer than both this computer's clock and the companion's, since the repeater ignores a command that isn't newer than the login. It reads `board`, `ver`, `get public.key`, which has to match the contact, the settings with `get` and the filters with `filter …`, leaving secrets out (a test checks `SETTINGS` and `NOT_COPIED` against the `get` keys in `cli.rs`; `mqtt.*`, `acl` and `region` aren't copied), and the battery with a status request. Only then does it write the settings as `set` commands to a new file (`nearby/file.rs`). It sends one command at a time and does not retry, so a late answer can't be taken for the next one.

With `--firmware` it then updates an nRF52840 board over this computer's Bluetooth. After the read it refuses a file for another board than `board` answers, as Terp or the official firmware names it (`nearby/names.rs`), and a battery under 3600 mV. It scans first, and stops before `ota start` when Bluetooth doesn't work or another board already waits for an update. Terp restarts into the Adafruit bootloader at `ota start`. The official firmware answers `start ota` with its address and advertises its own DFU service as `<board>_OTA`; `bluetooth.rs` connects to it and asks for the bootloader. The bootloader advertises as `AdaDFU`, at the board's address or that plus one in the last byte. Where addresses are shown and the repeater gave one, that picks the board; otherwise, as on macOS, it goes on only when one board waits. It sends the package with `ble_dfu.rs`, at most five times when a transfer breaks off, as the OTAFIX bootloader advertises again then. It still has the part it got and would add to it, so the next try only restarts it. It warns unless `get bootloader.ver` names OTAFIX, which Terp can't tell. Then it logs in again by the public key, reads everything again, and stops when the version lacks the commit in the file name, a setting differs, or only a repeater with the same name and another key answers. The Bluetooth steps are the trait `Air`, so `nearby/tests/sim.rs` runs all of it against a simulated companion, repeaters and Bluetooth; no real companion or repeater has run it.

`store.rs` keeps the settings text in fixed slots of two flash pages, each with a sequence number and checksum: two on nRF boards, four on ESP32. The valid slot with the highest number wins. A save writes another slot, the header last, and reads it back, so a power cut or failed write leaves the previous settings.

`store/posts.rs` keeps the room's posts in the flash pages after the slots: three on most boards, two on the Heltec T096. Each post is appended with a checksum, and only when a page is full is the oldest one erased. Records about the room's members go in between: one for each at its login or new route, and one with how far all have read, once nothing is left to send. The last one about each member moves along when its page is erased, up to half a page. A member's record counts only while the password and access rule that let it in are the same. A power cut loses at most the record being written, and the page being erased. It writes only once the settings store is open, as an earlier version's settings can be in those pages before that.

On ESP32, `store/partitions.rs` picks the place from the partition table. Our table has a partition for it. The official firmware's update page replaces only the app, so its table stays; then the slots go in its core dump partition, which neither our firmware nor a bootloader writes. Nothing older of ours is looked for there.

Earlier versions kept the settings in LittleFS, which `store/old.rs` only reads, at the first start when no slot is valid. MCRS up to 0.1.4 saved only what differed from their defaults, so `config.rs` fills in the defaults of then where they were not ours. `crates/terp-repeater/tests/old_settings.rs` loads settings that earlier versions saved; add a file there when the saved text changes. `official.rs` turns the files of the official repeater into our settings, and `official/littlefs1.rs` and `official/spiffs.rs` read its filesystem. On nRF boards both firmwares use the same flash pages. The first slots overwrite the old files, so on nRF boards the settings go to a spare slot outside those pages first, which is erased afterwards. On ESP32 the first slot is one that the old filesystem doesn't need to read them. The official firmware's files are only read there. With its table they are in the SPIFFS partition. Our full image replaces that table but doesn't reach them, and `crates/terp-esp32` then finds them by the flash size.

## platform

`crates/terp-esp32` and `crates/terp-nrf52840` are outside the Cargo workspace, because each has its own target, toolchain and lock file. Both give `store.rs` their flash.

`crates/terp-cli` is `terp`, the command line for owners, with its own workspace and lock file, so the firmware's build and tests stay without its libraries. `console.rs` sends commands over USB to Terp or the official firmware. Both echo what they get, so after each command it sends `get public.key`, and the full answer to that shows the command has finished, as the migration page does. `settings.rs` lists the settings it shows and reads `selftest`. `commands.rs` has the commands, on any port, so tests give it a simulated repeater; `main.rs` picks and opens the port. `update.rs` is `terp update`: it reads the key and `export config`, restarts the board into update mode with the 1200-baud touch, and compares both afterwards. `dfu.rs` speaks the serial protocol of Adafruit's bootloader as `tools/dfu.mjs` does, and its tests have a simulated bootloader; `package.rs` reads a `-dfu-ota.zip`. `ble_dfu.rs` is Nordic's legacy DFU over Bluetooth, ported from `nrf_ota`, with a simulated bootloader in its tests, and `bluetooth.rs` finds the one bootloader nearby and connects with `btleplug`. Commands after which the board restarts, such as `ota start`, go with `Console::last`, which sends no `get public.key` after them. `setup.rs` makes the settings of a new repeater from an owner's answers and is checked against the same files as the setup page (`terp-repeater/tests/setup-page/`); `settings_block.rs` puts them into an image. `new_board.rs` installs that image on a board: an nRF board through `update.rs`, a Heltec through `esp.rs`, which has `espflash` write the flash. `switch.rs` puts Terp on a repeater with the official firmware through the same steps, after saving a backup in the format of the migration page, and compares the settings afterwards.

`crates/terp-desktop` is a window (egui) on the library of `terp-cli`, so both change settings and update with the same code; `install.rs` there writes its progress to whatever is given, a terminal or the log in the window. `work.rs` runs one thing at a time on a thread beside the window, and catches its panics. `repeater.rs` reads a repeater and sends only the settings that changed, after checking them all. `new_board.rs` has the forms for a new board and for a switch from the official firmware.

`crates/xtask` is `cargo xtask`, with only the standard library. `app.rs` packs the desktop app for the system it runs on. `licences.rs` collects the licence texts of the packages in the firmware into one file. `main.rs` has the boards and builds them into `dist/`. `images.rs` makes the files from the ELF: the flat image as `objcopy -O binary` makes it, the `.uf2`, and the `-dfu-ota.zip` with the entries and init packet of `adafruit-nrfutil dfu genpkg`, stored. The JavaScript tests use its `uf2` and `dfu-package` commands for their images, so the pages are tested against the files the release has. `compare.rs` runs the simulated mesh against another commit, and builds the official firmware for `compare-official`.

- `esp32`: shared by the Heltec ESP32-S3 boards. Wi-Fi, update page, telnet and MQTT connections. Firmware has two update slots. It marks itself as working after the first watchdog check, or before a restart on purpose. Until then the official bootloader goes back to the previous app if it crashes. While updates are on, the page serves plain HTTP, and only `/update`, `/reboot` and `/status` are taken from the board itself (an IPv4 `Host`) or from `https://borrowcheckmate.github.io`, as `app/ota_page.rs` decides; any other `Origin` gets 403 before the body is read, and the setup page may read the answers. It sends no header that needs a CORS preflight, which the page does not answer, and pauses between requests, as the board takes one connection at a time. A failed upload leaves the old firmware selected: only a finished, verified image is activated.
- `nrf52840`: USB console, sleep and battery. Updates go through the bootloader, which firmware must not overwrite; `memory.x` sets the bounds. GPREGRET tells the bootloader which update mode to start: `ota start` for Bluetooth, `ota start usb` for a USB drive and a serial port, the 1200 baud touch for only the port.
- `peripherals`: the SX1262 radio and SSD1306 display, for any chip, and `i2c-sensors`, the sensors the official firmware finds on I²C: climate, power monitors, infrared temperature, distance and soil moisture. Each found one takes the next telemetry channel from 2 (the INA3221 three, the MLX90614 two), in the order of the official sensor table, at the first sample; a chip is known by its id where it has one, and a missing or failing one is left out. The RAK4631 board file powers the sensor slots (`WB_IO2`) and asks for the RAK12500 GPS (`gps.rs`, UBX over the same bus, told from an INA3221 by its answer): `periodic.rs` starts or stops it with the `gps` setting, and its position is a channel 1 reading that only askers with the location permission get. A serial GPS on `Serial1` (`serial_gps.rs`, NMEA through `gps_port.rs` of the nRF52840 crate) does the same when there is no RAK12500; it is listened to for at most 1.3 seconds a sample. Its tests run them on a simulated bus in `mock.rs`.

## Simulated mesh

In `crates/terp-repeater/tests/mesh/`, `sim.rs` implements `Platform` and `Radio` on a shared virtual clock and channel, and polls several `Repeater`s by hand. Time jumps to the next deadline, so runs are fast and repeatable. `sim/firmware.rs` has the firmwares a node can run, with their settings. `sim/link.rs` decides whether a packet on a link with an SNR is decoded, with fading per packet; only `load.rs` gives links an SNR, the other runs decode everything they hear. `main.rs` holds the tests. `room.rs` has those of the room server, with members (`room/member.rs`) that have their own encryption; `compare-official` runs them against the official room server too. `viewer.rs` writes the runs into `tools/mesh-viewer.html`, which plays them back, next to the official firmware if that is built in. On the website the page isn't filled in and loads `tools/mesh-runs.json`, which the official build writes. It colours real messages, spam and replays apart and counts them for each firmware. `viewer/attacks.rs` has the scenes with a spammer, `viewer/typical.rs` picks the run to show out of many, and `viewer/drops.rs` gives the reason a repeater didn't pass on what it heard, from what it did, as neither firmware reports it here. `compare.rs` measures the same runs over many seeds, and `cargo xtask compare-mesh` uses it to compare two commits. `load.rs` sends hours of traffic through the village, with a second transmitter that spams, and counts which real messages arrive. `load/table.rs` prints that for this fork and the official firmware, with `cargo xtask compare-official load`. `load/delivery.rs` measures messages with a known route, and floods in a dense village, with `cargo xtask compare-official delivery`. `load/capacity.rs` finds the highest rate of real messages at which 90% and 75% still arrive, with `cargo xtask compare-official capacity`. `official/` connects the official MeshCore repeater to the same channel: `shim.cpp` and its headers stand in for the board, and `node.rs` runs it as a node. Only `cargo xtask compare-official` builds that, with `--cfg official`.

## CI

| Workflow | Runs on | Does |
| --- | --- | --- |
| `unit-tests.yml` | PRs, `develop`, `main` | Tests, also of the settings tool, setup page and the simulated mesh page. A PR that changes only `**.md`, `docs/` or `tools/*.mjs`/`*.html` skips the Rust jobs. A PR that changes `crates/terp-repeater/src/`, `crates/terp-protocol/`, `crates/terp-repeater/tests/mesh/`, `crates/xtask/src/compare.rs` or `Cargo.lock` also compares with the base branch and with the official firmware |
| `cli.yml` | PRs and `develop` that change `crates/terp-cli/` or `crates/terp-desktop/` | Tests and lints `terp`, and the window on Linux and Windows; macOS is checked by hand. On `develop` also makes its packages, without keeping them |
| `check-firmware.yml` | PRs | Compiles every board and checks the firmware size |
| `compare-official.yml` | Request | Compares with the official firmware on the simulated mesh |
| `docs.yml` | PRs and `develop` that change `docs/`, `tools/`, `profiles/`, `README.md` or `CONFIG.md`; `development-build.yml` | Builds the website: the documentation in `docs/` with mdBook, the setup page, the migration page and the images of the pre-release `development`, named in `firmware/index.json`. Publishes it on GitHub Pages from `develop` |
| `performance-chart.yml` | `develop` when `crates/terp-repeater/src/`, `crates/terp-protocol/`, `crates/terp-repeater/tests/mesh/`, `crates/xtask/src/compare.rs` or `Cargo.lock` changed; request | Measures against the official firmware and commits `docs/src/performance.svg` and `.md` if they changed, with the runs that the website's viewer plays, `tools/mesh-runs.json` |
| `build-images.yml` | `develop` (except the chart commit), version tags | Builds firmware images for every board, and collects their licences |
| `development-build.yml` | After `build-images.yml` on `develop` | Puts those images in the pre-release `development`, in place of the previous ones, and starts `docs.yml` |
| `release.yml` | After `build-images.yml` for a pushed tag `v…` | Makes a draft release of those images, their licences and checksums. The owner publishes it |
