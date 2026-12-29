# Configuration

Terp uses a different configuration format to the official MeshCore repeater firmware, therefore if you are converting an existing repeater to Terp, the configuration will not be migrated. You will have to set up the repeater again as below.

When Terp is first installed, the repeater will have a default name `Repeater-XXXXXX`. It sends a zero-hop advert every four hours and a flood advert every 47 hours. To send a zero-hop advert, hold the `PRG` button until the display shows `Zero-hop advert sent`.

To perform initial configuration, either:

- Connect the repeater to your computer using USB and access the CLI using the USB serial port interface;
- Hold the `PRG` button to send a zero-hop advert to your companion device, and then log in using the remote management using the default password `meshcore`.

The CLI is privileged by default when accessed via USB serial port or Telnet. Meshcore remote management requires the correct admin password in order to make privileged changes to the configuration. You should change the password as soon as possible after setup to prevent others from making unauthorised changes to your repeater:

```
set password <password>
```

The password can have at most 15 characters, because the MeshCore app can't send more. A letter with an accent counts as two.

A second password only lets someone read, such as a family member or a program that keeps a graph:

```
set ro.password <password>
```

It has the same limit and must differ from the admin password. Whoever logs in with it sees the status, the neighbours, the owner and all sensors, and can subscribe to telemetry, but can't give commands that show or change settings. There is no default: without this password nobody can log in that way. `set ro.password` without a password removes it. A new one, or none, ends the logins it gave. At most 4 can be logged in this way at once; one more replaces the oldest login.

Anyone can log in as a guest, without a password. A guest sees the firmware's version, the status, the neighbours, the owner, the battery and the chip's temperature. To keep others out, set a password for guests:

```
set guest.password <password>
```

It has the same limit and must differ from the other two. A new one ends the logins of guests. Those on the access list still need none. `set guest.password` without a password lets everyone in again. Without a login, the name, the owner info, the regions and whether it repeats can still be asked.

A subscription is for apps and programs that ask for it. For at most an hour, the repeater then reads its sensors every minute and sends its telemetry when a value changed more than was asked. Admins can subscribe too. It needs a region: that of the request, or else the default one.

To view the currently stored configuration, when connected to the USB serial port CLI or Telnet interface:

```
export config
```

## Radio settings

Match the settings used by your local mesh network. For example, for 869.618MHz at 62.5KHz bandwidth, spreading factor 8, coding rate 6, 14dBm transmit power and 10% duty cycle:

```text
set radio 869.618,62.5,8,6
set tx 14
set dutycycle 10
reboot
```

The bandwidth must be one of the LoRa bandwidths: 7.8, 10.4, 15.6, 20.8, 31.25, 41.7, 62.5, 125, 250 or 500KHz. The spreading factor ranges from 5 to 12, and the coding rate from 5 to 8 (4/5 to 4/8).

Changes to the radio settings do not take effect until after a reboot.

## Repeater tier

`tier` ranges from 0 (default) to 10. Higher tiers give repeaters with better
coverage an earlier chance to forward flood traffic. CAD still checks for a busy
channel before transmitting.

```text
set tier 8
```

Changes apply immediately to newly queued packets; `unset tier` restores the image
default. Tiers 0, 2, 5 and 10 roughly match MeshCore `txdelay` windows of 0.6, 0.5,
0.35 and 0.1 respectively. Direct traffic is unaffected.

## Device identity

Each device generates a private key automatically on the first boot and it is stored in the config. This is used to generate the repeater's public key identity. Most of the time this is sufficient to be left as-is, however if you want to reuse the private key from a different firmware or repeater, you can override it manually:

```text
set prv.key <private-key>
reboot
```

`<private-key>` can either be a 64-character hexadecimal seed, or it can be a 128-character hexadecimal keypair as used by the official MeshCore repeater firmware.

`get prv.key` always prints the 128-character form, so the official firmware accepts it with `set prv.key`.

## Name and location

To customise the information that other people can see about the repeater, you can set the name, optional owner information and optional latitude/longitude location. This information is visible to anyone.

You can use a `|` pipe character to add new lines in the owner information. Coordinates use decimal degrees, for example `set lat 51.5074`. A GPS doesn't change them. For example:

```
set name My Repeater
set owner.info My Name|myemailaddress@somewhere.com
set lat 51.494720
set lon -0.135278
```

## ACLs

In addition to the password login method, ACLs can be set to allow certain companion devices admin access with or without the password, for convenience. With `read-only` instead of `admin`, they get what the read-only password gives, also when there is none. Similarly, you can deny login altogether to certain companion devices using their public key.

Use `unset acl <pubkey>` to remove an access rule, which restores the normal behaviour of the user requiring the password to log in. After changing the rule for a given user, they will have to log in again if they were already logged in. For example:

```
set acl D2AA1D73C8741626E74BA70C48E4CE38AA4186FCB356A7866A08AB30C3D6C7A1 admin
set acl D2AA1D73C8741626E74BA70C48E4CE38AA4186FCB356A7866A08AB30C3D6C7A1 read-only
set acl D2AA1D73C8741626E74BA70C48E4CE38AA4186FCB356A7866A08AB30C3D6C7A1 deny
unset acl D2AA1D73C8741626E74BA70C48E4CE38AA4186FCB356A7866A08AB30C3D6C7A1
```

## Another country or mesh

New repeaters start with the settings of the Dutch mesh. To use another preset, build the firmware with one of the files in [`profiles/`](https://github.com/borrowcheckmate/terp/tree/develop/profiles), such as `PROFILE=uk.conf`, or enter it as the profile when you run the Build Images workflow. On a repeater that already runs, use commands. This gives the same as the UK preset:

```
set radio 869.618,62.5,8,8
set path.hash.mode 2
set flood.advert.interval 0
region default <null>
region remove eu
region remove bx
region remove nl
region allowf *
reboot
```

A repeater that already has settings keeps them when you update, whatever the preset.

## Regions

A new repeater passes on messages for `eu`, `bx` and `nl`, with `nl` as its default region, and no messages without a region. Firmware built with a preset only has the regions of that preset.


Configure regions as on the official firmware. For example, with the `eng-ne` region:

```
region put my-region
region allowf my-region
region default my-region
```

Alternatively, flood for specific regions can be denied, for example:
```
region put another-region
region denyf another-region
```

Region capture is a Terp-specific option that automatically scopes non-region traffic that is received directly by the repeater (not forwarded from another repeater) into the default scope before forwarding. This can help in situations where new users may not know about regions yet. However, this can result in messages being duplicated if the message is also heard by another repeater that does not also perform region capture and forwards it unscoped. Enable with:

```
region capture true
```

Regions can be removed, for example:
```
region remove another-region
```

## Wi-Fi

Terp can connect to Wi-Fi for Telnet administration, automatic time sync and OTA updates.

Wi-Fi changes do not take effect until after a reboot, so issue a `reboot` command once done. For example:

```
set wifi.ssid My-Network
set wifi.pass mypassword
set wifi.telnet true
reboot
```

Telnet has the same privilege level as the serial console and requires no additional login, therefore you should only enable it only on a trusted network.

## Additional options

### Radio and adverts

| Command | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `set freq <MHz>` | `869.618` | Frequency in MHz | Changes only the frequency. Applies after a reboot. |
| `set radio.rxgain <state>` | `true` | `true`, `false` | More sensitive reception, for a little more power. Applies after a reboot. |
| `set radio.rxps <state>` | `off` | `on`, `off` | Lets the radio [sleep between listens](#a-radio-that-sleeps), for a smaller battery or solar panel. Applies after a reboot. |
| `set radio.fem.rxgain <state>` | `on` | `on`, `off` | Receive amplifier, on boards that have one. Applies after a reboot. |
| `set radio.fem.txgain <state>` | `on` | `on`, `off` | Transmit amplifier, on boards that have one. Applies after a reboot. |
| `set radio.preamble <mode>` | `official` | `official`, `short`, `busy` | **Experimental, never run on a board.** The preamble of what this repeater sends: as the official firmware (32 symbols up to spreading factor 8, 16 above), 16 symbols, or 16 only while the repeater is [busy](#when-the-repeater-is-busy). It listens for the official preamble either way. Shorter packets leave more airtime, but official nodes might miss them: the official firmware went from 16 to 32 because 16 was less reliable on weak links. |
| `set repeat <state>` | `on` | `on`, `off` | Whether it passes on messages of others. |
| `set advert.interval <minutes>` | `240` | Whole minutes, `0` = never; `1`–`59` becomes `60` | How often it announces itself to who hears it directly. With `0` it also skips the advert 30 seconds after startup, which the official firmware always sends. |
| `set flood.advert.interval <hours>` | `47` | Whole hours, `0` = never | How often it announces itself to the whole mesh. |

### Device

| Command | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `set sensor.interval <minutes>` | `10` | Whole minutes, `0` = never | How often it reads its sensors. |
| `set clock.mesh <state>` | `on` | `on`, `off` | Takes the time from the adverts of other nodes while nobody set the clock. |
| `gps on`, `gps off` | off | | Turns a GPS on or off. Only on a RAK4631 with a RAK12500 or a serial GPS such as the RAK12501; `gps` shows whether it has a fix. |
| `set usb.console <state>` | `on` | `on`, `off` | Commands over USB. Applies after a reboot. Before turning it off, make sure you can log in another way: USB is how you recover a forgotten password. |

A board without Wi-Fi forgets the time when it restarts. With `clock.mesh` it takes the time again
once 5 nodes agree on it, from adverts of the last two days, and most of those it heard. `clock`
shows how far it is. `clock sync` or NTP sets the clock better, and then the mesh no longer changes
it. Anyone can make up nodes, so don't rely on this time for more than a likely one.

### Forwarding limits

| Command | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `set flood.max.unscoped <hops>` | `5` | Integer `0`–`63` | Maximum hops for messages being flooded without a region. |
| `set flood.max.advert <hops>` | `3` | Integer `0`–`63` | Maximum hops for flooded node advertisements. |
| `set path.hash.mode <mode>` | `1` | `0` = 1 byte, `1` = 2 bytes, `2` = 3 bytes | Size of node identifiers in this repeater’s advert paths. Larger identifiers reduce collisions but use more space. |
| `set multi.acks <state>` | `0` | `0`, `1` | Adds a multipart copy when forwarding direct ACKs, followed by the ordinary ACK 300 ms later. Incoming multipart ACKs are supported with either setting. |
| `set advert.limit <mode>` | `drop` | `drop`, `count` | What happens to flood adverts that come too often or are old: not passed on, or passed on and only counted. |
| `set loop.detect <mode>` | `minimal` | `off`, `minimal`, `moderate`, `strict` | Stops forwarding packets that appear to have visited this repeater already. `strict` rejects on the first match; `minimal` tolerates more matches with short identifiers. |

`stats-adverts` shows how many adverts the advert limit has refused since startup, for example
`{"node_limit":12,"not_newer":3,"new_limit":0}`:

- `node_limit`: its node is over its own limit.
- `not_newer`: not newer than the last one of its node.
- `new_limit`: the limit that nodes it doesn't remember share is used up.

Each advert counts once, however often it is heard. With `advert.limit` set to `count`, the numbers
are what `drop` would give.

`stats-forward` shows what the repeater passed on since startup, and why it didn't pass on the rest,
for example
`{"floods":500,"routed":67,"region":12,"hops":340,"loops":0,"queue_full":0,"paused":0,"other":1}`:

- `floods`: flooded messages it passed on.
- `routed`: messages with a known route it passed on, as the next one on that route.
- `region`: from a region it doesn't have, or that is denied.
- `hops`: past a hop limit.
- `loops`: stopped by `loop.detect`.
- `queue_full`: too much was waiting to be sent.
- `paused`: with `repeat` off, or while the battery was too low to repeat.
- `other`: damaged, not signed right, or of a kind it doesn't know.

Messages for the repeater itself, copies of one it had, and routed messages that are for another
repeater aren't in it. What the limits and filters drop is in `stats-adverts` and `stats-filter`.
A message that wasn't passed on counts once, as long as it is among the last 64 of those. If a copy
over a shorter way is passed on later, it counts in both.

### Getting messages across

| Command | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `set direct.resend <state>` | `on` | `on`, `off` | Sends a message with a known route again when the next repeater isn't heard passing it on. |
| `set flood.resend <state>` | `on` | `on`, `off` | Sends a flood once more when a neighbour that needs this repeater for it isn't heard repeating it. |
| `set flood.skip <state>` | `on` | `on`, `off` | When a lot is on the air, leaves out our copy of a flood that two other repeaters were heard repeating. |

With `direct.resend`, a packet goes up to 3 more times to the next repeater, and up to 2 more times
to a receiver that should answer. Confirmations and answers go once more to their receiver, if the
repeater is quiet. It waits about 3 times the packet's length in between, and resends at most 30
times a minute.

`flood.resend` waits about 8 times the packet's length. It works while the repeater itself sent at
most 6% of the last minute, and leaves out neighbours that hardly ever repeat what it sends.

`flood.skip` works while packets of others fill at least 25% of the last minute. It never leaves out
a flood that a neighbour needs. For both, that is one that got at least 30% of its recent floods through this repeater
and wasn't heard repeating this one. Flooded direct messages are always repeated, within
`filter rate`.

`stats-delivery` shows what these did since startup, for example
`{"resent":41,"arrived_after_resend":25,"floods_resent":160,"floods_arrived_after_resend":19,"skipped":130}`.
The first two are of messages with a known route. An arrival counts when the next repeater is heard
passing the message on after we sent it again, so not when it can't be heard, nor after the last
time that a message with a known route is sent. In the simulated mesh about one in eight floods sent
again counts as arrived, and that is enough to pay off over a distance.

### Group messages on public channels

Anyone can read the Public channel and hashtag channels, whose key is derived from the name. A
repeater checks flooded group messages on those channels, with commands named as in the Dutch
MeshCore firmware, except `filter block`, which is our own. Without an argument, each shows its
setting.

**Terp doesn't pass on the Public channel**, unless you tell it to with
`filter block remove Public`. See [why](#why-these-defaults).

| Command | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `filter block <action>` | `Public` | `add <channel>`, `remove <channel>`, `list` | Passes on nothing of these channels: `Public`, and up to 4 hashtag channels such as `#name`. |
| `filter malformed <state>` | `on` | `on`, `off` | Drops messages whose text is empty, not valid UTF-8, of a type that apps don't show or with two or more spaces at the end, or whose time is zero. |
| `filter age <minutes>` | `off` | `1`–`10080`, `off` | Drops messages whose time is more than this far from the repeater's clock, before or after it. Does nothing while the clock is not set. |
| `filter watch <action>` | none | `add #name`, `remove #name`, `list` | Up to 4 hashtag channels that are checked besides Public. The name is written as in the app, `#` included. |

Only a message that its channel's key opens is checked. A private channel can share the first byte
of its key's hash with Public or a watched channel, so a message whose MAC doesn't match is passed
on. Direct messages and other channels are never checked.

A block only holds for this repeater: others still pass the channel on, and phones near the sender
still hear it. It can't be set for a private channel, whose key the repeater doesn't have, or for
one sender, as a name is only text that anyone can type.

`filter age` needs a right clock here and on the phones that send. A phone whose clock is an hour
behind has all its messages dropped by `filter age 60`. Set the clock with `clock sync` first and
start with a generous limit.

### Flooded direct messages

A phone floods a direct message only while it has no route to the receiver; once one arrives, the
answer brings a route back and the next ones go direct. So honest flooded direct messages are rare,
but a spammer can send new ones without end, and a repeater can't read them.

| Command | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `filter rate 02 <limit> <seconds>` | `02 auto` | `auto`, or limit `0`–`65535` and seconds `1`–`86400` | Passes on at most `limit` new flooded direct messages in `seconds`, from all senders together, and at most 40% of those from messages that entered the mesh at the same repeater, so that a spammer there leaves room for the others. While more than 20 new ones a minute come straight from phones, those of conversations (one sender to one receiver) that send more than 5 a minute together get 20% of the limit. The others join them when they are more than 20 a minute by themselves, as with spam from made-up senders. They come back one by one: with `02 5 60`, 5 at once, then one every 12 seconds. A limit of `0` is no limit. `auto` is 20 a minute, and 5 a minute while the repeater is [busy](#when-the-repeater-is-busy). |

The command is that of the Dutch MeshCore firmware, which limits any packet type and has a soft
cutoff as a fourth argument. Here only type `02` is limited, and the cutoff can only be `0`;
`auto` is our own. Direct messages on a route, acknowledgements and other packet types are never
limited.

The limit is shared, so during spam it also holds back honest flooded direct messages. The Dutch
MeshCore guide advises 20 a minute for a typical repeater, which loses none of them in the
simulated mesh but does little against spam, and 5 a minute for a busy or abused one, which
stopped a spammer on the Dutch mesh in July 2026 but also holds back honest ones. `auto` takes the
first while the repeater is quiet and the second while it is busy, so a repeater doesn't have to
be set by hand when spam starts. A limit you set holds, busy or not.

`stats-filter` shows how many messages each check has dropped since startup, for example
`{"malformed":14,"age":2,"blocked":40,"rate":31,"gate":5}`, where `rate` is `filter rate` and `gate` is
`dc.gate`. Each message counts once, however often it is heard.

### When the repeater is busy

A repeater measures how busy it is: the share of the last minute it spent transmitting, as Dutch
MeshCore's `dc.gate` does. That is not the duty-cycle limit, which counts over an hour. What the
protections below hold back because it is busy counts as transmitted too, or it would be quiet
again as soon as they work, and busy again a minute later.

The repeater is busy above `dc.gate.thresh` and quiet again below `dc.gate.thresh` minus
`dc.gate.hyst`. Then `filter rate 02 auto` is strict, and with `dc.gate on` floods of other
regions than the repeater's default region are not passed on. With the experimental
`radio.preamble busy`, it sends a shorter preamble. Without a default region, only
floods without a region are. Direct messages on a route are never held back.

| Command | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `set dc.gate <state>` | `off` | `on`, `off` (`1`, `0`) | While busy, passes on only floods of the repeater's own region. |
| `set dc.gate.thresh <percent>` | `8` | `1`–`100` | Busy above this share of the time transmitting. |
| `set dc.gate.hyst <percent>` | `3` | `0`–`50` | Quiet again this far below the threshold, and always once it sends nothing. |

`get dc.gate.status` shows the state, for example
`> duty 4%, shed 3%, heard 21%, busy for 140 s, gate on, gated 12`: the share of the last minute
spent transmitting, what was held back because the repeater is busy, and what it heard; how long
it has been busy or quiet; and how many floods the gate has dropped since startup.

`dc.gate` is off by default: see [why](#why-these-defaults).

Dutch MeshCore gates in steps, from the widest region down to its own, because its regions can lie
within each other. Here they can't, so there is one step: everything but the own region.

### Room server

A room is a message board that anyone with its password can read and post on with the MeshCore app.
Terp can run one next to the repeater, on the same board. To the app it is a node of its own, with
its own name and key. It is off by default. The [setup page](docs/src/setup.md) can turn it on in a new firmware file.

| Command | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `set room <state>` | `off` | `on`, `off` | Opens or closes the room. |
| `set room.name <name>` | Empty: the repeater's name with ` Room` after it | As `set name` | The name in the app. |
| `set room.password <password>` | `hello` | At most 15 bytes | Lets someone read and post. Empty lets everyone in. `hello` is the default of the official firmware, so choose your own. |
| `set room.read.only <state>` | `off` | `on`, `off` | Lets anyone with a wrong password read, but not post. |

After `set room on`, send `advert` so that the room shows up in the app. It advertises together with
the repeater from then on. The repeater's password makes someone an admin of the room, who can give
the repeater's commands there. Access rules for `admin` and `deny` also hold for the room; the
read-only password and rule are only for the repeater. A new room
password, or a change of `room.read.only`, logs everyone but admins out.

Someone who doesn't receive the advert can add the room with its public key, which `get room.key`
shows. As a link or QR code for the app that is
`meshcore://contact/add?name=<name>&public_key=<key>&type=3`, with `+` for each space in the name.

`room.post <text>` posts as the room itself. `get room.status` shows, for example,
`> open, key 1a2b3c4d, members 3, posts 12, received 5, sent 9`: how many are logged in, how many
posts it has, and how many it received and sent since startup.

It works as the official room server does, with the same limits: the last 32 posts of up to 151
bytes, and 32 members, of whom it forgets the one it heard longest ago. Someone who was away gets
the posts they missed after logging in again. These things differ:

* Posts and members are kept when the repeater restarts, in flash next to the settings. No one has to
  log in again, and everyone gets the posts they missed. Someone can get a post twice if the
  repeater restarted while it was sending posts. With long posts and many members it keeps
  fewer than 32 posts, but at least 20, and 10 on a Heltec T096. `erase config` erases both.
* The repeater goes first: a post waits until nothing else has to be sent, and the room is on air
  at most a tenth of the time.
* Someone can post 60 messages at once, and then one a minute.
* The room's key follows from the repeater's, so a backup of `prv.key` covers both.

### A radio that sleeps

Listening takes most of the energy of a repeater without Wi-Fi. With `radio.rxps on`, the radio
sleeps and listens in turns, just often enough to notice the 32 symbols that MeshCore sends before
every packet. At spreading factor 8 and 62.5 kHz it then listens 42% of the time. By the data sheet
of the radio, that is less than half of its current; nobody has measured it on Terp.

It is off by default, as the repeater can miss packets that it would hear otherwise: weak ones, and
those of nodes that send only 16 symbols, such as official firmware older than 1.16 and Terp with
another `radio.preamble` than `official`. At spreading factor 9 and above all nodes send 16, so there
the radio never sleeps. A receive amplifier goes on using its part. The Dutch MeshCore firmware has
the same setting with three levels; this is its level 2.

### Low voltage

Two protections make a battery last, for example on a solar-powered repeater. The first stops
repeating and stays reachable, the second turns everything off at a lower voltage.

| Command | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `set bat.gate <state>` | `off` | `on`, `off` | Stops passing on packets of others while the battery is low. |
| `set bat.gate.cut <mV>` | `3400` | `2000`–`30000`, below `bat.gate.resume` | It stops below this. |
| `set bat.gate.resume <mV>` | `3600` | `2000`–`30000`, above `bat.gate.cut` | It starts again at this. |

It measures once a minute, and stops or starts after three such measurements in a row, so a dip while
sending does nothing. Logins, commands, telemetry, adverts and the room go on. The defaults are for
one lithium-ion cell. To raise both, set `bat.gate.resume` first. `get bat.gate.status` shows what it does now, for example
`> on, holding back, 3350 mV`. The commands are those of the Dutch MeshCore firmware.

Low-voltage protection can help solar-powered repeaters avoid brownouts by putting the repeater into deep sleep when the battery voltage falls below the sleep threshold. It wakes when voltage reaches the wake threshold. 

| Command | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `set lowvoltage.enabled <state>` | `false` | `true`, `false` | Enables low-voltage protection. |
| `set lowvoltage.sleep <volts>` | `3.0` | Positive voltage, at most one decimal place; lower than `lowvoltage.wake` | Battery voltage at or below which the board enters low-voltage sleep. |
| `set lowvoltage.wake <volts>` | `3.3` | Positive voltage, at most one decimal place; higher than `lowvoltage.sleep` | Battery voltage at or above which the board wakes. |
| `set lowvoltage.interval <seconds>` | `300` | Integer `60`–`3600` | Interval between battery voltage checks while sleeping. |

## MQTT

MQTT publishes received and transmitted packet information to a server over Wi-Fi. All Heltec v3/v4/WSL3 firmware images include MQTT support.

You can configure up to three servers. Replace `<n>` below with `1`, `2` or `3`. Each has the same defaults. Use `set`, `get` and `unset` with the setting name as normal:

| Setting | Default | Accepted values | What it does |
| --- | --- | --- | --- |
| `mqtt.<n>.host` | Empty (disabled) | Hostname/IPv4 address, optionally with a port, or a URL using `mqtt://`, `mqtts://`, `ws://`, `wss://`, `http://`, `https://` | Broker endpoint. Empty disables this broker. WebSocket paths are supported; the default path is `/mqtt`. IPv6 and embedded URL credentials are not supported. |
| `mqtt.<n>.port` | `1883` | Port `1`–`65535` for a usable endpoint | Port for a bare host without its own port. URL schemes instead default to 1883 (MQTT), 8883 (MQTTS), 80 (WS/HTTP), or 443 (WSS/HTTPS); an explicit endpoint port overrides these. |
| `mqtt.<n>.username` | Empty | Text | Username for `password` authentication. |
| `mqtt.<n>.password` | Empty | Text | Password for `password` authentication. |
| `mqtt.<n>.auth` | `password` | `password` or `device` (case-insensitive) | Use configured credentials, or device-identity authentication with a signed token. Device mode requires a valid wall clock. |
| `mqtt.<n>.auth.audience` | Empty (use broker hostname) | Text | Audience in the device-authentication token. `mqtt.<n>.audience` is an accepted alias. |
| `mqtt.<n>.topic.root` | `meshcore/{IATA}/{PUBLIC_KEY}/packets` | Text; `{IATA}` and `{PUBLIC_KEY}` placeholders, also accepted as `<IATA>` and `<PUBLIC_KEY>` | Packet publication topic. Placeholders expand to the configured IATA value and the node's full public key. |
| `mqtt.<n>.iata` | `XXX` | Text | Value substituted for the IATA placeholder; intended as a location code. |

To disable an MQTT server, for example server `1`, do `unset mqtt.1` and then `mqtt restart`.

The NTP server defaults to `pool.ntp.org`. Use `set ntp <host>` to save a hostname
or IPv4 address (up to 253 bytes), `get ntp` to inspect it, or `unset ntp` to
restore the default. Changes apply at the next NTP sync attempt. The config-file
key is `ntp`.

## Why these defaults

The firmware has some opinionated defaults when compared to the official repeater firmware:

* Flood adverts are sent every 47 hours, as the Dutch mesh advises. Flooded adverts are extremely
  wasteful and take up a lot of airtime across long distances, so don't send them more often.
* A new repeater only passes on messages with a region it knows. Turn on the others with
  `region allowf *`.
* Zero-hop adverts are sent every 4 hours to populate neighbour lists.
  It is useful to know about repeaters nearby and to be able to see neighbours
  in repeater telemetry, but we avoid sending information about them too often.
* Of one node, a repeater passes on 3 flood adverts, then one an hour. Adverts that are not newer than
  its last one are dropped. A node whose clock went back may have to wait a day. The limits can't be
  changed, but `set advert.limit count` only counts what they would drop.
* The clock takes its time from the mesh, so that it is right again after a power cut without
  anyone doing something. The room needs it for the times of its posts.
* The Public channel is blocked. Since October 2026 the Dutch mesh gets
  [spam](https://spamtest.elektrovodka.nl), much of it there: sentences that look like real ones,
  under ever new names and with made-up routes, so a repeater can hardly tell them from the rest.
  Real messages on Public aren't passed on either. If you want them, use
  `filter block remove Public`.
* Malformed group messages on the Public channel and watched hashtag channels are dropped. The
  official apps show only plain text in a group. Spam on the Dutch mesh is also sent again, as are
  messages of others, with one more space at the end each time, so that they count as new. Of 190
  messages on 29 December 2026, 77 ended with two spaces or more, all of which looked like spam or copies.
  `filter age` is off, because the clocks of phones and repeaters are often wrong; a wrong one would
  drop real messages.
* At most 20 flooded direct messages a minute are passed on, as Dutch MeshCore advises for a
  typical repeater, and 5 while the repeater is busy, as it advises for a busy or abused one:
  `filter rate 02 auto`. In the simulated mesh that keeps 79–88% of group messages under spam of
  flooded direct messages instead of 48–60%, and loses no honest flooded direct messages.
* `direct.resend`, `flood.resend` and `flood.skip` are on. In the simulated mesh, resending raises the messages that
  arrive over 9 hops on the first try from 38% to 79%, and with skipping 84% arrive in a dense,
  busy mesh, against 56% with the official firmware. See [the measurements](docs/src/simulated-mesh.md#known-routes-and-dense-meshes).
  Resending costs airtime only on the route itself, and official firmware ignores a second copy.
  Sending floods again brings 88% of the group messages across three villages instead of 76%, for
  about a third more airtime. During spam it does nothing, as the repeaters then send too much.
* Busy is above 8% of the time transmitting, and quiet again below 5%. Dutch MeshCore's 5% and 2%
  made the strict limit hold back honest flooded direct messages at 10 a minute.
* `dc.gate` is off. Against spam in another region it keeps 99% of the own region's messages
  instead of 58%, but messages that are really in another region then reach only the repeaters
  next to their sender, as soon as they alone keep the repeater busy. Turn it on where traffic of
  other regions is the problem: `set dc.gate on`.
* The default flood max for flood adverts, both scoped and unscoped, is 3 hops. This is configurable
  but the default should prevent the spread of flood adverts from going too far.
* The default flood max for unscoped traffic is 5 hops.
* There is no default flood max for scoped traffic. We want to encourage regions being used to
  sufficiently contain flood traffic, as this will be essential to avoid mesh scaling issues.
* Flood loop detection defaults to `minimal`, which drops at 4/2/1 matches for 1/2/3-byte paths.
* Guests can log in and see telemetry without a password, unless `guest.password` is set. Everyone likes being able to see
  which repeaters can hear which other repeaters, so that anyone can help to improve coverage
  when needed.
* A RAK4631 looks for these sensors on its I²C bus at the start, as the official firmware does:
  SHTC3 (RAK1901), LPS22HB (RAK1902), BME680 (RAK1906), SHT4x, AHT10/AHT20, BME280, BMP280,
  BMP085/BMP180, the power monitors INA219, INA226, INA260 and INA3221, MLX90614, VL53L0X and the
  RAK12035 soil moisture sensor. A BME680 reports no air quality index, which needs Bosch's closed
  library. Guests see only the battery and the chip's temperature, as with the official firmware;
  admins and read-only logins also see the sensors.
  `set sensor.interval 0` stops all sensor readings.
* GPS is off, as with the official firmware, because a receiver uses much more power than the rest
  of a repeater. With `gps on`, a RAK12500, or a serial GPS such as the RAK12501, is read with the other sensors, every `sensor.interval`,
  and admins and read-only logins see its last position in telemetry; guests don't. It never appears in adverts.
  The RAK12500 is looked for first. A serial GPS has to send NMEA at 9600 baud to the port of slot A,
  and is looked for in the first seconds after a start. `gps off` stops the satellite receiver of a
  RAK12500, but not a serial GPS: that goes on using power until you take it out. Neither has been
  tried on a board yet.
