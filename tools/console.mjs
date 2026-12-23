// A repeater's console over Web Serial, and the setup page's settings as its
// commands. No DOM code.

import { sameValue } from './switch.mjs';

const pause = (ms) => new Promise((done) => setTimeout(done, ms));
const encode = (text) => new TextEncoder().encode(text);
/** What a command line of the official firmware holds, and enough for ours. */
const LINE = 159;

/**
 * One open port. Both firmwares echo what they get, so a second, read-only
 * command after each one is a fence: its echo and complete answer prove that the
 * first has finished.
 */
export class SerialCLI {
  /** `log` gets each line sent and received, and whether it may hold a secret. */
  constructor(port, { log = () => {}, secret = () => true, settle = 1600 } = {}) {
    Object.assign(this, { port, log, secret, settle, buffer: '', dead: null, reader: null, writer: null });
  }

  async open(baudRate = 115200) {
    await this.port.open({ baudRate });
    this.writer = this.port.writable.getWriter();
    this.reader = this.port.readable.getReader();
    this.task = this.read();
    await pause(this.settle);
  }

  async read() {
    const decoder = new TextDecoder();
    try {
      while (true) {
        const { value, done } = await this.reader.read();
        if (done) break;
        this.buffer += decoder.decode(value, { stream: true });
        if (this.buffer.length > 1000000) throw Error('Serial buffer exceeded 1 MB');
      }
    } catch (error) {
      this.dead = error;
    } finally {
      this.dead ??= Error('Serial disconnected');
    }
  }

  async close() {
    try {
      await this.reader?.cancel();
      await this.task;
    } finally {
      this.reader?.releaseLock();
      this.writer?.releaseLock();
      await this.port.close();
    }
  }

  async command(line) {
    if (/[\x00-\x1f\x7f]/.test(line)) throw Error('Control character in command');
    if (encode(line).length > LINE) throw Error('Command exceeds serial line limit');
    if (this.dead) throw this.dead;
    this.buffer = '';
    this.log(`TX ${line}`, this.secret(line));
    await this.writer.write(encode(`${line}\r`));
    // Sending the fence separately avoids filling the source's UART receive buffer.
    await pause(100);
    await this.writer.write(encode('get public.key\r'));
    const deadline = Date.now() + 10000;
    const need = line === 'get public.key' ? 2 : 1;
    while (Date.now() < deadline) {
      if (this.dead) throw this.dead;
      const lines = this.buffer.replace(/\r/g, '').split('\n');
      let seen = 0;
      for (let i = 0; i < lines.length - 1; i++) {
        if (lines[i].trim() !== 'get public.key' || ++seen !== need) continue;
        if (!lines.slice(i + 1, -1).some((l) => /^(?:\s*->\s*)?> [a-f\d]{64}\s*$/i.test(l))) continue;
        const output = lines
          .slice(0, i)
          .filter((l) => l.trim() !== line)
          .map((l) => l.replace(/^\s*-> ?/, ''))
          .join('\n')
          .trimEnd();
        this.log(`RX ${output || '(empty)'}`, this.secret(line));
        return output;
      }
      await pause(25);
    }
    // Do not allow a late response to be mistaken for the next transaction.
    this.dead = Error('Serial response timeout; disconnect and reconnect before retrying');
    throw this.dead;
  }

  async get(key) {
    const matches = [...(await this.command(`get ${key}`)).matchAll(/^> ?(.*)$/gm)];
    return matches.length === 1 ? matches[0][1].trim() : null;
  }

  /** The last command: it restarts the board, so the port is closed at once. */
  async reboot() {
    this.log('TX reboot', false);
    await this.writer.write(encode('reboot\r'));
    // The firmware waits 2 seconds. A board that restarts under an open port
    // can crash macOS.
    await pause(200);
    await this.close();
  }
}

const COMMANDS = {
  'node.name': 'name',
  'remote.password': 'password',
  'identity.lat': 'lat',
  'identity.lon': 'lon',
  'radio.tx_power_dbm': 'tx',
  'radio.duty_cycle_percent': 'dutycycle',
};
const RADIO = ['radio.frequency_hz', 'radio.bandwidth_hz', 'radio.spreading_factor', 'radio.coding_rate'];

const unescaped = (value) => value.replace(/\\(.)/g, (_, c) => ({ n: '\n', r: '\r' })[c] ?? c);
const parse = (text) =>
  new Map(
    text
      .split(/\r?\n/)
      .filter((line) => line.includes('=') && !line.startsWith('#'))
      .map((line) => [line.slice(0, line.indexOf('=')), unescaped(line.slice(line.indexOf('=') + 1))]),
  );

/**
 * The settings text of `buildSettings` as console commands. `current` is what
 * `export config all` says now. With `regions`, the repeater gets exactly those
 * of the text; without, it keeps its own.
 */
export function commandsFor(text, current, regions) {
  const settings = parse(text);
  settings.delete('version');
  const commands = [];
  const [hz, width, factor, rate] = RADIO.map((key) => settings.get(key));
  commands.push(`set radio ${hz / 1e6},${width / 1e3},${factor},${rate}`);
  const wanted = new Map();
  for (const [key, value] of settings) {
    if (RADIO.includes(key)) continue;
    if (key.startsWith('region.') && key !== 'region.capture') wanted.set(key.slice(7), value);
    else if (key === 'owner.info') commands.push(`set owner.info ${value.replaceAll('\n', '|')}`);
    // An empty value would be read as no value.
    else if (key.startsWith('mqtt.')) commands.push(`set ${key} ${value || '""'}`);
    else commands.push(`${key === 'region.capture' ? 'region capture' : `set ${COMMANDS[key] ?? key}`} ${value}`.trim());
  }
  if (regions) {
    const standard = wanted.get('default');
    wanted.delete('default');
    for (const key of parse(current).keys()) {
      const name = key.slice(7);
      if (key.startsWith('region.') && !['*', 'default', 'capture'].includes(name) && !wanted.has(name)) {
        commands.push(`region remove ${name}`);
      }
    }
    for (const [name, flood] of wanted) {
      if (name !== '*') commands.push(`region put ${name}`);
      commands.push(`region ${flood === 'true' ? 'allowf' : 'denyf'} ${name}`);
    }
    commands.push(`region default ${standard}`, 'region save');
  }
  const long = commands.find((line) => encode(line).length > LINE);
  if (long) throw Error(`${long.split(' ')[1]} is too long to send over USB.`);
  return commands;
}

/** The names of settings that `config` does not have as `text` says. */
export function notTaken(text, config, regions) {
  const has = parse(config);
  // The firmware turns the | of the owner information into a new line.
  const plain = (key, value) => (key === 'owner.info' ? value.replaceAll('|', '\n') : value);
  const same = (key, a, b) => sameValue(key.replace('identity.', ''), plain(key, a), plain(key, b));
  return [...parse(text)]
    .filter(([key]) => key !== 'version' && !key.startsWith('radio.fem.') && (regions || !key.startsWith('region.')))
    .filter(([key, value]) => {
      // "No default region" is saved as no line.
      if (key === 'region.default' && value === '<null>') return has.has(key);
      return !has.has(key) || !same(key, has.get(key), value);
    })
    .map(([key]) => key);
}

/**
 * Sends `text` to a repeater that already runs Terp, checks what it saved and
 * restarts it. `model` is what its `board` command must answer.
 */
export async function applySettings({ port, text, regions, model, onProgress = () => {}, settle }) {
  const link = new SerialCLI(port, { settle });
  let open = true;
  try {
    await link.open();
    if (!/\b(Terp|MCRS)\b/.test(await link.command('ver'))) {
      throw Error('This board does not run Terp. Install the file you make with this page instead.');
    }
    const board = (await link.command('board')).replace(/^> ?/, '').trim();
    if (board !== model) throw Error(`This board is a ${board || 'device this page does not know'}, not the one you chose in step 1.`);
    const commands = commandsFor(text, await link.command('export config all'), regions);
    for (const [index, line] of commands.entries()) {
      onProgress(index / commands.length);
      const answer = await link.command(line);
      // Only the V4.3 can switch its receive amplifier.
      if (line.startsWith('set radio.fem.') && /Not supported/.test(answer)) continue;
      if (/^\s*(?:> )?(?:Err|Unknown|Not supported|CLI: denied)/im.test(answer)) {
        const [verb, key] = line.split(' ');
        throw Error(`The repeater refused "${verb} ${key}". The settings before it are saved.`);
      }
    }
    const missing = notTaken(text, await link.command('export config all'), regions);
    if (missing.length) throw Error(`These settings did not arrive: ${missing.join(', ')}. Try again.`);
    open = false;
    await link.reboot();
  } finally {
    if (open) await link.close();
  }
}
