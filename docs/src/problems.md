# Problems

## Nobody sees the repeater

- Compare `get radio` with a device that works on your mesh. Frequency, bandwidth and spreading factor have to be the same.
- Radio settings only change after a `reboot`.
- Run `advert.zerohop` near another device. If that one sees it, the radio works and the distance or the antenna is the problem.

## Messages on Public don't come through

Terp doesn't pass on the Public channel, because of the spam there. Run `filter block remove Public` to change that. `filter block` shows [what is blocked](settings.md#group-messages-on-public-channels), and `stats-filter` how many messages were.

## Forgotten admin password

Connect over USB, which needs no password, and run `set password <password>`. It can have at most 15 characters. If `usb.console` was turned off this doesn't work; log in as an admin in another way, such as a device on the access list.

## It came back as another node

The private key was lost or replaced. If you have a backup, run `set prv.key <key>` and `reboot`. Without a backup the old identity can't be recovered.

## Wrong date or time

Run `clock sync` from the app, or `time <seconds since 1970>` over USB. With Wi-Fi the repeater sets its clock by itself.

## It doesn't start after an update

- nRF boards: press reset twice, quickly, and copy the `.uf2` file again. Out of reach, new firmware that keeps crashing [waits for a file over Bluetooth](install.md#nrf-boards).
- Heltec boards: install the `-merged.bin` file over USB. The settings stay.

## Something else

Search the [issues](https://github.com/borrowcheckmate/terp/issues) or open a new one. Remove keys, passwords and your location from what you post.
