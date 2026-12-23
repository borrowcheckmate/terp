// node --test tools/console.test.mjs
//
// The commands in crates/terp-repeater/tests/setup-page/*.commands are what the
// module makes of the settings next to them. tests/mesh/console.rs types them
// on a simulated repeater.

import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { describe, test } from 'node:test';

import { applySettings, commandsFor, notTaken } from './console.mjs';
import { DEVICES } from './setup.mjs';

const FIXTURES = '../crates/terp-repeater/tests/setup-page/';
const read = (path) => readFileSync(new URL(path, import.meta.url), 'utf8');
const text = read(`${FIXTURES}nl-pasted.conf`);
const KEY = 'ab'.repeat(32);

test('the commands the firmware is tested with', () => {
  const path = `${FIXTURES}nl-pasted.commands`;
  const commands = commandsFor(text, 'region.old=true\nregion.eu=true\n', true);
  if (process.env.UPDATE) writeFileSync(new URL(path, import.meta.url), `${commands.join('\n')}\n`);
  assert.equal(`${commands.join('\n')}\n`, read(path), 'run with UPDATE=1 and check the difference');
});

test('without commands in the form the regions stay', () => {
  const commands = commandsFor(text, 'region.old=true\n', false);
  assert.ok(!commands.some((line) => /^region (?!capture)/.test(line)));
  assert.deepEqual(notTaken(text, text.replace(/^region.*\n/gm, ''), false), []);
});

test('an empty MQTT value is sent as one', () => {
  const v4 = read(`${FIXTURES}heltec-v4.conf`).replace(/^mqtt.1.password=.*$/m, 'mqtt.1.password=');
  assert.ok(commandsFor(v4, '', false).includes('set mqtt.1.password ""'));
});

test('a line too long for the console is refused by name', () => {
  assert.throws(() => commandsFor(`${text}mqtt.1.host=${'x'.repeat(200)}\n`, '', false), /^Error: mqtt\.1\.host is too long/);
});

test('what did not arrive is named, and never its value', () => {
  assert.deepEqual(notTaken(text, text, true), []);
  assert.deepEqual(notTaken(text, text.replace('node.name=Dak', 'node.name=Huis').replace(/^remote.password.*\n/m, ''), true), [
    'node.name',
    'remote.password',
  ]);
  assert.deepEqual(notTaken('identity.lat=52.09\n', 'identity.lat=52.090000\n', true), []);
});

test('the names boards call themselves', () => {
  const files = { 'heltec-v3': 'heltec_v3', 'heltec-v4': 'heltec_v4', 'heltec-wsl3': 'heltec_wsl3' };
  for (const [id, { model }] of Object.entries(DEVICES)) {
    assert.ok(read(`../boards/${files[id] ?? id}.rs`).includes(`const MODEL: &str = "${model}";`), id);
  }
});

/** A port with a repeater behind it that answers `answers`, else `OK`. */
function repeater(answers = {}) {
  const typed = [];
  let out;
  let line = '';
  const port = {
    typed,
    opened: false,
    readable: new ReadableStream({ start: (controller) => { out = controller; } }),
    writable: new WritableStream({
      write(bytes) {
        for (const c of new TextDecoder().decode(bytes)) {
          if (c !== '\r') {
            line += c;
            continue;
          }
          const say = (answer) => out.enqueue(new TextEncoder().encode(`${line}\r\n${answer.replaceAll('\n', '\r\n')}\r\n`));
          if (line === 'get public.key') say(`> ${KEY}`);
          else {
            typed.push(line);
            const answer = answers[line] ?? 'OK';
            say(Array.isArray(answer) ? answer.shift() : answer);
          }
          line = '';
        }
      },
    }),
    async open() { port.opened = true; },
    async close() { port.opened = false; },
  };
  return port;
}

const answers = { ver: 'v1.19.0 (Terp 0.4.0 underneath)', board: 'Heltec V3', 'export config all': `version=1\n${text}` };
const small = 'version=1\nnode.name=Dak\nradio.frequency_hz=869618000\nradio.bandwidth_hz=62500\nradio.spreading_factor=7\nradio.coding_rate=5\n';
const send = (port, more) => applySettings({ port, text: small, regions: false, model: 'Heltec V3', settle: 0, ...more });

describe('sending', () => {
  test('settings, then a restart with the port closed', async () => {
    const port = repeater({ ...answers, 'export config all': small });
    await send(port);
    assert.deepEqual(port.typed, [
      'ver', 'board', 'export config all', 'set radio 869.618,62.5,7,5', 'set name Dak', 'export config all', 'reboot',
    ]);
    assert.equal(port.opened, false);
  });

  test('nothing to another board or firmware', async () => {
    for (const [more, why] of [[{ board: 'RAK4631' }, /is a RAK4631, not/], [{ ver: 'v1.19.0' }, /does not run Terp/]]) {
      const port = repeater({ ...answers, ...more });
      await assert.rejects(send(port), why);
      assert.ok(!port.typed.some((line) => line.startsWith('set') || line === 'reboot'));
      assert.equal(port.opened, false);
    }
  });

  test('stops at a refusal, without showing the value', async () => {
    const port = repeater({ ...answers, 'set name Dak': 'Error: invalid name' });
    await assert.rejects(send(port), /refused "set name"\. The settings before it are saved/);
    assert.ok(!port.typed.includes('reboot'));
    assert.equal(port.opened, false);
  });

  test('no restart when something is missing afterwards', async () => {
    const port = repeater({ ...answers, 'export config all': small.replace('Dak', 'Huis') });
    await assert.rejects(send(port), /did not arrive: node\.name/);
    assert.ok(!port.typed.includes('reboot'));
  });

  test('a V4 without the switch for its amplifier', async () => {
    const more = `${small}radio.fem.rxgain=true\n`;
    const port = repeater({ ...answers, board: 'Heltec V4', 'set radio.fem.rxgain true': 'Not supported', 'export config all': small });
    await send(port, { text: more, model: 'Heltec V4' });
    assert.equal(port.typed.at(-1), 'reboot');
  });
});
