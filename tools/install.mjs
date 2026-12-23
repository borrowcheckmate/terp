// The steps of installing over Web Serial, without any DOM code: a merged
// ESP32-S3 image, or an nRF52840 DFU package. What talks to an ESP32 is passed
// in, so that Node can test the steps.

import { DfuError, touch, transfer } from './dfu.mjs';
import { readPackage } from './firmware-settings.mjs';

// The devices, by the name in their file names: the ESP32-S3 boards here, the
// nRF52840 boards below. `flashMB` is as `--flash-size` in `cargo xtask build`.
//
// `amplifierDb` is what the amplifier behind the radio chip adds, from the
// board files of the official firmware: variants/heltec_v4/platformio.ini (10
// gives 22 dBm) and variants/heltec_t096/platformio.ini (9 gives about 22).
// Meshtastic's LoRaFEMInterface.cpp has 11 (V4.2) and 13 (V4.3) for the V4 and
// 14 for the T096. Never measured here.
//
// `rxSwitch`: has `radio.fem.rxgain`, as boards/heltec_v4.rs, on the V4.3 only.
export const BOARDS = {
  'heltec-v3': { name: 'Heltec V3', model: 'Heltec V3', picture: 'heltec_v3', flashMB: 8 },
  'heltec-v4': { name: 'Heltec V4', model: 'Heltec V4', picture: 'heltec_v4', flashMB: 16, amplifierDb: 12, rxSwitch: true },
  'heltec-wsl3': { name: 'Heltec WSL3', model: 'Heltec Wireless Stick Lite V3', picture: 'heltec_wsl3', flashMB: 8 },
};

// `models` share one file. `solar`: made to run on a battery and a panel.
export const NRF_BOARDS = {
  rak4631: { name: 'RAK4631', model: 'RAK4631', picture: 'rak_4631' },
  'solar-p1': { name: 'Solar P1 or P1 Pro', model: 'SenseCAP Solar Node P1', models: ['Solar P1', 'Solar P1 Pro'], picture: 'sensecap_solar', solar: true },
  'xiao-nrf52840': { name: 'XIAO nRF52840', model: 'XIAO nRF52840', picture: 'xiao_nrf52' },
  'heltec-t096': { name: 'Heltec T096', model: 'Heltec T096', picture: 'heltec_t096', amplifierDb: 13 },
};

/** The board a file is for, going by its name, or `null`. */
export function boardOf(fileName) {
  const boards = Object.keys({ ...BOARDS, ...NRF_BOARDS }).join('|');
  return fileName.match(new RegExp(boards, 'i'))?.[0].toLowerCase() ?? null;
}

// The newest images are published next to the page: firmware/index.json,
// `{ "version": "…", "files": ["…"] }`, with the files beside it. By the end of
// their names, the kind for a first install comes first.
export const KINDS = { esp: ['-merged.bin', '-upgrade.bin'], nrf: ['-dfu-ota.zip', '.uf2'] };

// What `onProgress` reports as a step, for a page to show.
export const STEPS = {
  connect: 'Connecting to the board…',
  erase: 'Preparing the board. Leave the cable in and this page open.',
  write: 'Writing. Leave the cable in and this page open.',
  verify: 'Checking what was written…',
  restart: 'Restarting the board…',
};

// The loader for an ESP32, downloaded only when someone installs.
export const loadEsp = () => import('./vendor/esptool-js/bundle.js');

/** The published files, or `null` if there are none, as on a local server. */
export async function loadIndex(fetch, url) {
  try {
    const response = await fetch(url, { cache: 'no-cache', signal: AbortSignal.timeout(10000) });
    if (!response.ok) return null;
    const { version, files } = await response.json();
    if (typeof version !== 'string' || !Array.isArray(files)) return null;
    // Names only: no path may lead somewhere else.
    return { version, files: files.filter((name) => typeof name === 'string' && /^[\w.-]+$/.test(name)) };
  } catch {
    return null;
  }
}

export function releaseFile(index, device, kind) {
  return index?.files.find((name) => boardOf(name) === device && name.endsWith(kind)) ?? null;
}

export async function download(fetch, url) {
  const response = await fetch(url, { signal: AbortSignal.timeout(120000) });
  if (!response.ok) throw new Error(`${url}: ${response.status}`);
  return new Uint8Array(await response.arrayBuffer());
}

/**
 * Downloads the published file `name` for `device` and `kind`. When that file
 * is gone, because the website published a new version while the page was
 * open, the index at `indexUrl` is read once more, and if it now names another
 * file for the same device and kind, that one is downloaded instead. The index
 * is read at most once per call, so that nothing can loop. Returns the index in
 * effect, the newly read one when there was one and otherwise the old one, with
 * the file that was downloaded, or `null` when none could be.
 */
export async function publishedFile(fetch, indexUrl, index, name, device, kind) {
  try {
    return { index, file: { name, bytes: await download(fetch, new URL(name, indexUrl)) } };
  } catch {
    const fresh = await loadIndex(fetch, indexUrl);
    const next = fresh ?? index; // An unreadable index keeps the old one.
    const other = releaseFile(next, device, kind);
    if (!other || other === name) return { index: next, file: null };
    try {
      return { index: next, file: { name: other, bytes: await download(fetch, new URL(other, indexUrl)) } };
    } catch {
      return { index: next, file: null };
    }
  }
}

// The boards that may be behind a USB vendor and product ID, by the board files
// of boards/, of the bootloaders and of the official firmware. A RAK4631 and the
// official firmware of the T096 use the same, as do the Seeed boards.
const RAK_OR_T096 = ['rak4631', 'heltec-t096'];
const SEEED = ['solar-p1', 'xiao-nrf52840'];
const USB_BOARDS = {
  '239a:0029': RAK_OR_T096,
  '239a:002a': RAK_OR_T096,
  '239a:8029': RAK_OR_T096,
  '239a:802a': RAK_OR_T096,
  '239a:0071': ['heltec-t096'],
  '239a:8071': ['heltec-t096'],
  '2886:0044': SEEED,
  '2886:0045': SEEED,
  '2886:0059': SEEED,
  '2886:8044': SEEED,
  '2886:8045': SEEED,
};

// Where the settings of an nRF52840 board start (crates/terp-nrf52840/memory.x),
// less the lowest address an application starts at.
export const NRF_IMAGE_MAX = 0xed000 - 0x26000;

// Where `meshcore` in crates/terp-esp32/partitions.csv starts. The settings and
// the official firmware's files lie behind it, and a write must stay in front.
export const IMAGE_END = 0x620000;

const BAUD = 460800;

const AGAIN = 'Then try again and choose the port once more.';
const DOWNLOAD_MODE =
  'Put the board in download mode: hold the PRG button (also called BOOT or USER), ' +
  `press RST once, then let go of PRG. ${AGAIN}`;

export const MESSAGES = {
  'no-port':
    'No port was chosen. Connect the board with a USB cable that can carry data, not only charge, ' +
    'try again and pick its port in the list. If the list stays empty, the computer may need a ' +
    'driver for the USB chip of the board.',
  busy:
    'The port could not be opened. Close serial monitors, flash tools and other tabs that use the ' +
    'board, or unplug it and plug it in again. On Linux your user may also need access to serial ' +
    `ports (the dialout group). ${AGAIN}`,
  'no-answer': `The board did not answer. Nothing was written. ${DOWNLOAD_MODE}`,
  'unknown-size': `The size of the board's flash could not be read, so nothing was written. ${DOWNLOAD_MODE}`,
  lost:
    'The connection broke off while writing, for example because the cable came loose. The board ' +
    'can always be brought back: plug it in again and start again. If it does not answer, ' +
    DOWNLOAD_MODE.replace('Put', 'put'),
  verify:
    'What the board holds is not what was sent. Start again. If it happens again, use another ' +
    'cable or another USB port.',
  load: 'The part of this page that talks to the board could not be loaded. Reload the page and try again.',
  'nrf-no-answer':
    'The board did not answer and nothing was changed. It is probably not in update mode: use ' +
    'the "Restart it into update mode" button on this page, or press its reset button twice, ' +
    'quickly, until a USB drive appears. Then try again and choose the port of the board.',
  'nrf-lost':
    'The connection broke off, for example because the cable came loose. The repeater will not ' +
    'run until an update is complete, but its update mode and settings are still there. Plug it ' +
    'in again, press reset twice quickly, then try again and choose the port once more.',
  'nrf-refused':
    'The board got the whole file but did not restart, so it did not accept it. Press reset ' +
    'twice quickly and try again. Check that the file is for this board.',
};

export class InstallError extends Error {
  constructor(kind, message = MESSAGES[kind], cause) {
    super(message, { cause });
    this.kind = kind;
  }
}

/** Why `image`, as `recognise` in setup.mjs has it, can't be installed, or `null`. */
export function refuse(image) {
  if (image.ext === 'uf2') return 'A .uf2 file is copied to the board instead.';
  if (image.esp && image.suffix !== '-merged') {
    return (
      'This file is for an update over Wi-Fi and can not be installed over USB: it is only the ' +
      'program, without the start-up code that has to be at the start of the memory. ' +
      'For USB, choose the file that ends in -merged.bin.'
    );
  }
  if (!(image.esp ? BOARDS : NRF_BOARDS)[image.board]) {
    return (
      'The file name does not say which board the file is for, so this page can not check it. ' +
      'To install over USB, keep the name the file was downloaded with.'
    );
  }
  return null;
}

async function choosePort(serial) {
  try {
    return await serial.requestPort();
  } catch (error) {
    throw new InstallError('no-port', undefined, error);
  }
}

/** A port for `image`, which is refused if the port shows it is for another. */
async function chooseNrfPort(serial, image) {
  const reason = refuse(image);
  if (reason) throw new InstallError('refused', reason);
  const port = await choosePort(serial);
  const { usbVendorId: vendor, usbProductId: product } = port.getInfo();
  const id = [vendor, product].map((part) => part?.toString(16).padStart(4, '0')).join(':');
  const boards = USB_BOARDS[id];
  if (boards && !boards.includes(image.board)) {
    const found = boards.map((board) => NRF_BOARDS[board].name).join(' or ');
    throw new InstallError(
      'wrong-board',
      `The chosen port is of a ${found}, not of a ${NRF_BOARDS[image.board].name}. Nothing was written.`,
    );
  }
  return port;
}

/** Asks a running board to restart into update mode. */
export async function enterUpdateMode({ serial, image, sleep }) {
  const port = await chooseNrfPort(serial, image);
  try {
    await touch(port, { sleep });
  } catch (error) {
    throw new InstallError('busy', undefined, error);
  }
}

/**
 * Sends the application of the DFU package in `image.bytes` to a board in
 * update mode. The bootloader and the settings stay. `onProgress` as for
 * `install`; `sleep` and `ackMs` are for tests.
 */
export async function installNrf({ serial, image, onProgress = () => {}, sleep, ackMs }) {
  const port = await chooseNrfPort(serial, image);
  const firmware = readPackage(image.bytes);
  if (firmware.bin.length > NRF_IMAGE_MAX || firmware.bin.length % 4) {
    throw new InstallError('refused', 'The firmware in this file has a size that no board takes. Nothing was written.');
  }
  onProgress('connect');
  try {
    await transfer(port, firmware, {
      sleep,
      ackMs,
      onProgress: (sent, total) => {
        // After the first message the board erases, which takes a while.
        if (sent === 1) onProgress('erase');
        else if (sent < total) onProgress('write', sent / total);
        else onProgress('restart');
      },
    });
  } catch (error) {
    if (!(error instanceof DfuError)) throw new InstallError('busy', undefined, error);
    const kind = { start: 'nrf-no-answer', transfer: 'nrf-lost', restart: 'nrf-refused' }[error.stage];
    throw new InstallError(kind, undefined, error);
  }
}

/**
 * Writes `image.bytes` to the start of the flash of the board on a port that
 * the user chooses, and verifies it. Nothing else is erased or written.
 * `load` gives the library: `{ ESPLoader, Transport }`. `onProgress` gets a
 * step and, while writing, how far it is from 0 to 1.
 *
 * Returns `{ restarted }`, or throws an `InstallError`.
 */
export async function install({ serial, load, image, onProgress = () => {} }) {
  const reason = refuse(image);
  if (reason) throw new InstallError('refused', reason);
  const board = BOARDS[image.board];
  if (image.bytes.length > IMAGE_END) {
    throw new InstallError('refused', 'This file is so large that it would overwrite the settings. Nothing was written.');
  }

  // First, while the browser still counts the click as the user's.
  const port = await choosePort(serial);

  let library;
  try {
    library = await load();
  } catch (error) {
    throw new InstallError('load', undefined, error);
  }

  onProgress('connect');
  const transport = new library.Transport(port);
  // The library logs to the console without a terminal.
  const terminal = { clean() {}, write() {}, writeLine() {} };
  const loader = new library.ESPLoader({ transport, baudrate: BAUD, terminal });
  try {
    try {
      await loader.main();
    } catch (error) {
      // What `port.open` throws for a port that is taken.
      if (error.name === 'NetworkError' || error.name === 'InvalidStateError') {
        throw new InstallError('busy', undefined, error);
      }
      if (/unexpected chip|failed to autodetect/i.test(error.message)) throw wrongChip(null, error);
      throw new InstallError('no-answer', undefined, error);
    }
    if (loader.chip.CHIP_NAME !== 'ESP32-S3') throw wrongChip(loader.chip.CHIP_NAME);
    await checkSize(loader, board);

    onProgress('write', 0);
    try {
      await loader.writeFlash({
        fileArray: [{ address: 0, data: image.bytes }],
        flashMode: 'keep',
        flashFreq: 'keep',
        flashSize: 'keep',
        eraseAll: false,
        compress: true,
        reportProgress: (_file, written, total) => {
          if (written < total) onProgress('write', written / total);
          else onProgress('verify');
        },
        // With this the library compares what the flash holds, and throws.
        calculateMD5Hash: md5,
      });
    } catch (error) {
      throw new InstallError(/md5/i.test(error.message) ? 'verify' : 'lost', undefined, error);
    }

    onProgress('restart');
    try {
      // The library only releases the reset line, so pull it first.
      await transport.setRTS(true);
      await loader.after('hard_reset');
    } catch {
      return { restarted: false };
    }
    return { restarted: true };
  } finally {
    await close(transport);
  }
}

function wrongChip(name, cause) {
  const found = name ? `This is an ${name}, not an ESP32-S3.` : 'This is not an ESP32-S3.';
  return new InstallError(
    'wrong-chip',
    `${found} The file is only for a Heltec V3, V4 or WSL3. Nothing was written.`,
    cause,
  );
}

async function checkSize(loader, board) {
  let size;
  try {
    size = await loader.detectFlashSize();
  } catch (error) {
    throw new InstallError('unknown-size', undefined, error);
  }
  const found = /^(\d+)MB$/.exec(size ?? '');
  if (!found) throw new InstallError('unknown-size');
  if (Number(found[1]) !== board.flashMB) {
    throw new InstallError(
      'flash-size',
      `The connected board has ${found[1]} MB of flash, but a ${board.name} has ${board.flashMB} MB. ` +
        'This file is for another board. Nothing was written. Get the file for your own board.',
    );
  }
}

/** Frees the port for a next try. After a pulled cable this may never end. */
async function close(transport) {
  let timer;
  try {
    await Promise.race([
      transport.disconnect(),
      new Promise((resolve) => {
        timer = setTimeout(resolve, 2000);
      }),
    ]);
  } catch {
    // The port is gone or was never opened.
  } finally {
    clearTimeout(timer);
  }
}

// MD5 as hex, which the chip computes over what it holds. Web Crypto has none.
const SHIFT = [7, 12, 17, 22, 5, 9, 14, 20, 4, 11, 16, 23, 6, 10, 15, 21];
const SINES = Array.from({ length: 64 }, (_, i) => Math.floor(Math.abs(Math.sin(i + 1)) * 2 ** 32) >>> 0);

export function md5(bytes) {
  const data = new Uint8Array((((bytes.length + 8) >> 6) + 1) << 6);
  data.set(bytes);
  data[bytes.length] = 0x80;
  const view = new DataView(data.buffer);
  view.setUint32(data.length - 8, (bytes.length * 8) >>> 0, true);
  view.setUint32(data.length - 4, Math.floor(bytes.length / 2 ** 29), true);

  const state = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476];
  for (let at = 0; at < data.length; at += 64) {
    let [a, b, c, d] = state;
    for (let i = 0; i < 64; i++) {
      const round = i >> 4;
      const f = [(b & c) | (~b & d), (d & b) | (~d & c), b ^ c ^ d, c ^ (b | ~d)][round];
      const g = [i, 5 * i + 1, 3 * i + 5, 7 * i][round] % 16;
      const sum = (a + f + SINES[i] + view.getUint32(at + 4 * g, true)) | 0;
      const shift = SHIFT[4 * round + (i % 4)];
      [a, d, c, b] = [d, c, b, (b + ((sum << shift) | (sum >>> (32 - shift)))) | 0];
    }
    [a, b, c, d].forEach((word, i) => {
      state[i] = (state[i] + word) | 0;
    });
  }
  return state
    .flatMap((word) => [0, 8, 16, 24].map((shift) => ((word >>> shift) & 0xff).toString(16).padStart(2, '0')))
    .join('');
}
