# Simulated mesh

![One message spreading through twelve simulated repeaters](mesh.svg)

Testing a mesh normally takes a lot of radios and patience. Here, complete repeaters run
together on a simulated radio channel: minutes of traffic take milliseconds, and every run
can be repeated exactly and [played back in a browser](https://github.com/borrowcheckmate/terp/blob/develop/CONTRIBUTING.md#simulated-mesh). Each
pull request shows what it does to the mesh, before and after.

It also runs the official MeshCore repeater, built from its own unmodified code. These are
averages of 200 runs, against version 1.19.0. All rows use the radio settings of the Dutch mesh:
869.618 MHz, 62.5 kHz, SF7, coding rate 4/5 and a preamble of 32 symbols.

## Normal traffic

First, without regions:

| Mesh | Firmware | Delivered | Time to cross | Collisions | Airtime |
| --- | --- | --- | --- | --- | --- |
| Village, 12 repeaters | Official | 99.8% | 2.3 s | 47.4 | 10.6 s |
| | This fork, same settings | 100.0% | 2.5 s | 43.5 | 10.6 s |
| | This fork, own defaults | 100.0% | 2.5 s | 43.3 | 10.6 s |
| | Half of each | 99.9% | 2.4 s | 44.7 | 10.6 s |
| Line, 4 repeaters | Official | 100% | 1.8 s | 0 | 0.9 s |
| | This fork, same settings | 100% | 1.9 s | 0 | 0.9 s |
| | This fork, own defaults | 100% | 1.9 s | 0 | 0.9 s |
| | Half of each | 100% | 1.9 s | 0 | 0.9 s |

* **Same settings** compared with **Official**: both may send 50% of the time, which is the
  official default. Advert hop limit, advert intervals, loop detection, path hash size and
  multi acks are equal too. The flood hop limit is 63 here and 64 there.
* **Own defaults** and **Half of each** are not equal settings: each firmware keeps its own.
  The official one may send 50% of the time, this fork 10%. Flood hop limits are 64 against 5,
  and 8 against 3 for adverts.

Second, both with the advice for the Dutch mesh: the same limits, and the regions `eu`, `bx`
and `nl`. Messages are sent in region `nl`. A test checks that both repeat those, and not
messages without a region.

| Mesh | Firmware | Delivered | Time to cross | Collisions | Airtime |
| --- | --- | --- | --- | --- | --- |
| Village, 12 repeaters | Official | 99.7% | 2.4 s | 47.9 | 11.1 s |
| | This fork | 100.0% | 2.6 s | 44.1 | 11.1 s |
| | Half of each | 99.9% | 2.5 s | 44.8 | 11.1 s |
| Line, 4 repeaters | Official | 100% | 1.9 s | 0 | 0.9 s |
| | This fork | 100% | 2.0 s | 0 | 0.9 s |
| | Half of each | 100% | 1.9 s | 0 | 0.9 s |

No settings can make these equal: how long each waits before repeating, and the channel
check before sending (the official one has it off).

* Both firmwares deliver practically everything, also when they share a mesh.
* With six repeaters that all hear each other, this fork has fewer collisions: 4.1 against 5.9,
  and 4.0 against 5.8 with the Dutch setup. Everything arrives with both.
* In the village there are a few fewer collisions with this fork: 44 against 48, and a message
  takes 0.2 s longer to cross.
* Both send the same preamble, the signal that announces a packet, so their packets take equally long.
* Five repeaters that can't hear each other answer a discovery request about equally well
  with both: 41 to 43% of the replies arrive. With upstream v0.3.2 none did.

These runs have no noise or differences in signal strength, and how the official firmware
notices a busy channel is modelled. Read the numbers as a comparison, not as a prediction for
a real mesh. Run it yourself with `cargo xtask compare-official`.

## Busy and spammed

A phone sends messages into the village, with both firmwares on the Dutch setup. A second
transmitter at the other end spams. The numbers are the share of real messages that reached
the repeaters.

### What the attacks are

The second transmitter, the attacker, keeps to the duty cycle like a real radio. What it sends:

- **Junk on an unknown channel:** group messages on a channel that no repeater has the key
  for. A repeater can't tell them from messages on a private channel, so both firmwares have
  to repeat them. The work on this is in [issue 11](https://github.com/borrowcheckmate/terp/issues/11).
- **Junk on the Public channel:** made-up contents sealed with the key of the Public channel,
  which everyone has. Terp doesn't pass that channel on unless its owner allows it, and then
  opens them and drops what isn't text; the official firmware repeats them.
- **Replayed messages:** real messages from earlier, sent again unchanged. A repeater can only
  tell by remembering them.
- **Adverts of one node:** ever newer adverts of one made-up node, each validly signed. A
  repeater can only limit how many of one node it passes on.
- **Adverts of new nodes:** adverts of ever new made-up nodes.
- **Flooded direct-message spam:** direct messages between made-up nodes, flooded as to a
  contact without a route. A repeater can't read them, so it can only limit their rate.
  When the spammer reaches several repeaters, each passes its own share
  ([issue 99](https://github.com/borrowcheckmate/terp/issues/99)).
- **Messages in another region:** group messages with the transport code of `eu` instead of `nl`.

The [playback page](https://borrowcheckmate.github.io/terp/tools/mesh-viewer.html) shows the
first four: 24 packets in 36 seconds, 40 a minute, while the phone sends 3 real messages. Each
firmware shows its typical run out of 100, the one nearest the median of real messages delivered.

Here links differ in strength, as in a real mesh where the far repeaters are near the edge
of range. Each link has an average signal-to-noise ratio that falls with distance, and each
packet fades by a random amount for each receiver, the same for both firmwares. A packet is
decoded when its SNR is at least what the chip needs at the spreading factor: −7.5 dB at SF7,
from the SX1261/2 datasheet. The neighbours of the village stay 6 to 10 dB above that and lose
up to a few packets in a hundred. Repeaters and radios a bit farther apart, which didn't hear
each other before, now do over weak links that lose a tenth to half of their packets.

What this rests on, besides the datasheet, is assumed: SNR falls with the cube of the distance,
fading spreads 3 dB, and a preamble shorter than 32 symbols needs 1.5 dB more for each halving,
which follows MeshCore's field tests rather than a published figure (`MESH_PREAMBLE_DB=0`
switches that off). The coding rate doesn't count: at 4/5 and 4/6 it only detects errors, and
we found no published gain in dB for 4/7 and 4/8. A packet that is too weak still collides with
others, and channel checks still notice every linked radio. All of this is in
`crates/terp-repeater/tests/mesh/sim/link.rs`.

So the published figures alone show no cost for `radio.preamble short`: its shorter packets
only gain, 4 points at 25 messages a minute. With the assumed 1.5 dB, 10 messages a minute
lose 0.3 points and the gain at 25 a minute shrinks to 3.

The cases of the chart in the README are measured again after every change:

{{#include performance.md}}

"From several places": the messages come from four places in the village instead of one phone.
"Half official": in the Terp column, half of the repeaters run the official firmware.
"Flooded direct-message spam": the real messages are direct messages, flooded as to a contact
without a route. "Junk on an unknown channel": the repeaters can't read it, as on a private channel.
The official numbers are averages of 5 runs, those of Terp of 20.

More cases, updated by hand. They are older than the table above: measured before links differed
in strength, and while the simulator let this fork notice a transmission 4 ms later than the
official firmware, which cost this fork some messages:

| Real a minute | Spam a minute | Official | This fork |
| --- | --- | --- | --- |
| 10 | none | 99.8% | 99.8% |
| 15 | none | 98.7% | 99.2% |
| 19 | none | 95.1% | 96.2% |
| 25 | none | 85.9% | 86.6% |
| 30 | none | 77.2% | 78.2% |
| 45 | none | 58.1% after 5.4 s | 60.1% after 2.0 s |
| 5 | 25 junk messages | 59.0% | 58.3% |
| 5 | 25 junk messages on the Public channel | 59.0% | 98.9% |
| 5 | 25 replays of 500 messages | 60.5% | 98.9% |
| 5 | 25 replays of 6 hours | 60.5% | 61.3% |
| 5 | 25 adverts of one node | 83.5% | 98.3% |
| 5 | 25 adverts of new nodes | 83.0% | 90.0% |
| 5 | 25 flooded direct messages | 59.8% | 86.5% |
| 5 | 25 messages in another region | 59.0% | 57.9%, with `dc.gate on` 98.8% |
| 5 | 100 junk messages | 47.8% | 47.2% |
| 5 | 100 junk messages on the Public channel | 47.8% | 92.2% |
| 5 | 100 replays of 500 messages | 48.2% | 91.6% |
| 5 | 100 replays of 6 hours | 47.5% | 52.2% |
| 5 | 100 adverts of one node | 71.8% | 85.5% |
| 5 | 100 adverts of new nodes | 72.8% | 79.0% |
| 5 | 100 flooded direct messages | 45.7% | 78.6% |
| 5 | 100 messages in another region | 47.8% | 46.7%, with `dc.gate on` 92.3% |

* **Neither firmware protects against junk on a channel it can't read.** One transmitter that
  keeps to the duty cycle, about 25 packets a minute, costs both firmwares about 40% of the messages.
* **This fork drops junk on the Public channel.** Anyone can seal a message with its key, but
  made-up contents are rarely plain text in UTF-8, so `filter malformed` drops them at the first
  repeater. Junk that is sealed with the key and looks like text gets through, as does junk
  whose MAC doesn't match, which a repeater can't tell apart from a private channel.
* **This fork doesn't repeat recent messages that are sent again.** It remembers the last
  2048 packets on nRF boards and 1024 on ESP32 boards, the official firmware 160. The
  simulated repeaters remember 1024, over 3 hours at 5 messages a minute. What is still
  lost to 500 replayed messages is lost to the spammer's own transmissions.
* **A longer recording still gets through.** A repeater forgets the oldest packet first, and
  each replay that it repeats pushes out another. 6 hours here is about 2000 messages.
* **This fork limits adverts.** Of one node it repeats 3, then one an hour, and only newer ones
  than the last. All nodes that it doesn't remember share a limit of 360 an hour, after the first
  240. During a flood of adverts from new nodes, honest nodes it doesn't remember are held back too.
* **This fork limits flooded direct messages, more strictly when it is busy.** A phone floods one
  only while it has no route to the receiver, and a repeater can't read it. A quiet repeater
  passes on 20 a minute; one that transmits more than 8% of the time, 5. Spam of 25 or 100 a
  minute makes the repeaters busy, so the group messages keep 87% and 79% instead of 60% and 56%,
  and 2 real flooded direct messages a minute keep 88% and 79% instead of 60% and 48%. Without
  spam, real ones up to 10 a minute all arrive. With Dutch MeshCore's 5% threshold, 10 a minute
  would lose 1.2 points, so the threshold is 8%. At 10 spam a minute the repeaters don't get busy,
  and nothing changes.
* **More than 20 flooded direct messages a minute straight from phones count as spam.** A repeater
  then holds back the spam from phones it hears itself to a fifth of its limit. Measured with
  links that differ in strength: next to 60 spam a minute, 92% instead of 67% of 2 real direct
  messages a minute arrive, and 91% instead of 71% of 5 group messages. Next to 25 spam a minute
  it gains 2 to 4 points. Up to 20 real ones a minute from one phone lose nothing; at 30 a minute they lose
  2 points. Real ones that enter at the same repeater as 60 spam a minute lose 3 points more.
* **During that spam, slow conversations are spared.** Only conversations that send more than 5
  a minute share that fifth, and the others only when they are more than 20 a minute by
  themselves. So a phone or a program that floods one conversation no longer silences a phone next
  to it. Simulated, 40 runs of an hour: of 2 real direct messages a minute, 82% instead of 36%
  arrive next to 25 a minute in one conversation from the same place, and 95% instead of 23% next
  to 60. A real conversation of more than 5 a minute gains nothing, and spam between ever new
  made-up nodes is not held back better by this.
* **`dc.gate` sheds other regions, but is off.** While busy it passes on only floods of the own
  region. Spam in `eu` then costs the `nl` messages almost nothing. But real messages in `eu`
  reach only the repeaters next to the phone (16.7%) as soon as they alone make the repeaters
  busy, from 15 a minute with a threshold of 5% and from 30 with 8%. So an owner turns it on
  where other regions are the problem.
* **In busy traffic both keep 95% up to 19 messages a minute.** Above that this fork delivers
  about as much, and at 45 a minute much sooner: it drops a forwarded flood that waited 10
  seconds, the official firmware keeps it. See [issue 47](https://github.com/borrowcheckmate/terp/issues/47).
* Collisions lose messages before the duty cycle does, which in theory allows 26 a minute on both.

`cargo xtask compare-official load` prints every rate, with delays, airtime and how the limit is
calculated. It takes about ten minutes on ten cores.

## Known routes and dense meshes

The tables above count floods. A direct message to a contact with a known route goes from
repeater to repeater instead, and the confirmation comes back the same way. Here phones at both
ends of the village, and in two places in between, send each other one about every 10 seconds, once,
without the phone trying again. For 9 hops two villages lie in a row, with a phone at each end.
Averages of 10 runs of an hour:

| Route | Floods a minute | Firmware | Delivered | Confirmed | Airtime |
| --- | --- | --- | --- | --- | --- |
| 2 hops | 0 | Official | 74.7% | 58.9% | 0.38% |
| | | Half of each | 80.1% | 64.1% | 0.46% |
| | | Terp, `direct.resend off` | 76.4% | 61.2% | 0.40% |
| | | Terp | 86.2% | 74.8% | 0.57% |
| 2 hops | 25 | Official | 33.8% | 16.6% | 7.89% |
| | | Half of each | 43.3% | 20.8% | 7.91% |
| | | Terp, `direct.resend off` | 37.6% | 18.9% | 7.87% |
| | | Terp | 56.2% | 29.9% | 7.97% |
| 9 hops | 0 | Official | 34.9% | 15.9% | 0.67% |
| | | Half of each | 49.8% | 25.3% | 0.91% |
| | | Terp, `direct.resend off` | 37.8% | 16.9% | 0.70% |
| | | Terp | 78.5% | 57.3% | 1.46% |
| 9 hops | 15 | Official | 7.6% | 0.8% | 4.69% |
| | | Half of each | 18.6% | 4.6% | 4.80% |
| | | Terp, `direct.resend off` | 7.0% | 0.8% | 4.65% |
| | | Terp | 55.7% | 32.3% | 5.24% |

The official firmware sends such a packet once at each hop, so one weak link loses it. Terp sends it
again until it hears the next repeater pass it on (`direct.resend`).

A flood gets lost in the same way where only one repeater leads further. Here villages lie in a
row, with a phone at both ends that send group messages. In the last case someone sends junk from
the first village:

| Villages | Messages a minute | Junk a minute | Firmware | Repeaters reached | Reached the far phone | Airtime |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | 5 | none | Official | 94.9% | 92.0% | 1.77% |
| | | | Half of each | 95.2% | 93.7% | 1.94% |
| | | | Terp, `flood.resend off` | 95.1% | 93.1% | 1.78% |
| | | | Terp | 95.4% | 94.1% | 2.13% |
| 3 | 5 | none | Official | 84.2% | 72.4% | 1.76% |
| | | | Half of each | 88.3% | 81.1% | 2.04% |
| | | | Terp, `flood.resend off` | 86.1% | 76.4% | 1.80% |
| | | | Terp | 91.5% | 87.5% | 2.38% |
| 2 | 15 | none | Official | 78.3% | 65.8% | 4.24% |
| | | | Half of each | 80.5% | 70.5% | 4.92% |
| | | | Terp, `flood.resend off` | 77.8% | 64.6% | 4.23% |
| | | | Terp | 81.2% | 72.4% | 5.28% |
| 1 | 5 | 25 | Official | 79.9% | 75.1% | 8.04% |
| | | | Half of each | 77.5% | 72.3% | 8.10% |
| | | | Terp, `flood.resend off` | 78.3% | 72.5% | 8.00% |
| | | | Terp | 77.4% | 71.8% | 8.12% |

Terp sends a flood once more when a neighbour that needs it for floods isn't heard repeating it
(`flood.resend`). That pays off over a distance, and does little within one village. Junk that a
repeater can't tell apart from messages costs Terp 2 to 3 points more than the official firmware there.

In a dense mesh all repeaters repeat every flood, although one or two would do. Here everything
in the village is half as far apart, and one phone sends group messages:

| Messages a minute | Junk a minute | Firmware | Delivered | Airtime |
| --- | --- | --- | --- | --- |
| 5 | none | Official | 100.0% | 1.90% |
| | | Terp | 100.0% | 1.91% |
| 15 | none | Official | 86.7% | 4.93% |
| | | Terp | 97.1% | 3.64% |
| 30 | none | Official | 55.6% | 6.33% |
| | | Terp | 84.4% | 4.90% |
| 5 | 25 | Official | 42.0% | 6.67% |
| | | Terp | 71.2% | 4.89% |

Terp leaves out its copy when two other repeaters already sent theirs and a lot is on the air
(`flood.skip`). In the village at its normal distances that changes little, as most repeaters there
are needed.

`cargo xtask compare-official delivery` measures these tables, in about fifteen minutes.

## Highest message rate

How many real messages a minute the village takes before fewer than 90% or 75% of them reach
the repeaters, with both firmwares on the Dutch setup and no spam: SF7 at 62.5 kHz, coding rate
4/5. The rates were measured from 10 to 60 a minute, every 5, then every rate in between.
Updated by hand, before links differed in strength and before the correction above.

| Messages come from | Firmware | 90% arrives up to | 75% arrives up to | Of the theoretical limit, at 90% |
| --- | --- | --- | --- | --- |
| One phone | Official | 22 a minute | 31 a minute | 85% |
| | This fork | 22 a minute | 32 a minute | 86% |
| Several places | Official | 15 a minute | 36 a minute | 58% |
| | This fork | 14 a minute | 34 a minute | 55% |

* **Both firmwares take about as much.** The differences of 1 or 2 messages a minute are within
  the spread of the runs.
* **The theoretical limit is the same for both:** 26 messages a minute. Each packet of 45 bytes
  takes 233 ms with the official firmware and 234 ms with this fork, and a repeater may send
  10% of the time. Sharing the channel with the repeaters it hears would allow 37. This is
  theory: no repeater can do better, and collisions lose messages well before it.
* From several places, fewer messages arrive at low rates too, so 90% is reached sooner,
  while 75% holds longer than from one phone.

`cargo xtask compare-official capacity` measures it again, in about ten minutes on ten cores.
