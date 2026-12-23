// The DOM side of setup.html.

import { applySettings } from './console.mjs';
import { fillSettings, readSettings } from './firmware-settings.mjs';
import { installPanel, wifiPanel } from './install-ui.mjs';
import { BOARDS, KINDS, loadIndex, publishedFile, releaseFile } from './install.mjs';
import { abroad, label, places, suggest } from './nl-regions.mjs';
import { describePower } from './power.mjs';
import * as setup from './setup.mjs';

const $ = (id) => document.getElementById(id);
const form = $('form');
const offerInstall = installPanel(form);
const offerWifi = wifiPanel(form);
const country = () => form.elements.country.value;
const device = () => form.elements.device?.value ?? '';
const TEXTS = [
  'name', 'password', 'password2', 'lat', 'lon', 'wifiSsid', 'wifiPass', 'paste', 'power', 'antenna',
  'owner', 'advert', 'floodAdvert', 'mqttHost', 'mqttIata', 'mqttUser', 'mqttPass',
  'roomName', 'roomPassword',
];
const CHECKS = ['lowVoltage', 'rxAmplifier', 'telnet', 'room', 'roomReadOnly'];
/** The fields a device fills in that the owner changed by hand. */
const changed = new Set();
const FIRMWARE = new URL('../firmware/', import.meta.url);
const INDEX = new URL('index.json', FIRMWARE);
// Linked, not copied: the drawings are not ours. One commit, so they can't change.
const PICTURES = 'https://cdn.jsdelivr.net/gh/meshcore-dev/flasher.meshcore.io@45a5257bf792b11a83f4c51c18d4f312addfb677/img/';
const KIND_TEXT = {
  esp: ['First install, over USB', 'Update over Wi-Fi'],
  nrf: ['Over USB from this page, or update over Bluetooth', 'A .uf2 file that you copy to the board'],
};
const fetched = new Map(); // Downloaded files by name, ready to use.
let index; // The files published next to the page, if any.
let profiles;
let image; // The file chosen by hand: its bytes and what it is.
let unreadable = ''; // Why the chosen file could not be read.
let chosen = 0;
let suggested = ''; // The commands the page put in the field, to tell them from the owner's.
let url;

const show = (id, text) => { $(id).textContent = text; };

function setError(field, message = '') {
  show(`${field}-error`, message);
  $(field).setAttribute('aria-invalid', Boolean(message));
}

function forget() {
  $('done').hidden = true;
  if (url) URL.revokeObjectURL(url);
  url = undefined;
}

/** A picture next to a name that says the same. It is gone when it can't be loaded. */
function picture(name, className) {
  const img = Object.assign(document.createElement('img'), {
    className, alt: '', loading: 'lazy', referrerPolicy: 'no-referrer', src: `${PICTURES}${name}.svg`,
  });
  img.addEventListener('error', () => img.remove());
  return img;
}

function listDevices() {
  const choices = Object.entries(setup.DEVICES).flatMap(([id, board]) =>
    (board.models ?? [board.name]).map((name) => [id, name, board.picture]),
  );
  choices.sort(([, a], [, b]) => a.localeCompare(b));
  $('devices').replaceChildren(
    ...choices.map(([id, name, drawing], index) => {
      const label = Object.assign(document.createElement('label'), { className: 'choice' });
      const input = Object.assign(document.createElement('input'), { type: 'radio', name: 'device', value: id });
      // Where an error puts the focus.
      if (!index) input.id = 'device';
      const chip = Object.hasOwn(BOARDS, id) ? 'esp32' : 'nrf52';
      label.append(input, picture(chip, 'chip'), name, picture(drawing, 'board'));
      return label;
    }),
  );
}

/** Fills in what belongs to the device and shows only what it has. */
function pickDevice() {
  for (const [field, value] of Object.entries(setup.defaultsFor(device(), changed))) {
    $(field)[typeof value === 'boolean' ? 'checked' : 'value'] = value;
  }
  const esp = Object.hasOwn(BOARDS, device());
  $('wifi').hidden = !esp;
  $('network').hidden = !esp;
  $('rx').hidden = !setup.DEVICES[device()]?.rxSwitch;
  setError('device');
  // "Update over Wi-Fi" must not turn into ".uf2" with another kind of board.
  if (device() && $('kinds').dataset.type !== deviceType()) {
    $('kinds').dataset.type = deviceType();
    form.elements.kind.value = '0';
    $('kinds').querySelectorAll('span').forEach((span, i) => { span.textContent = KIND_TEXT[deviceType()][i]; });
  }
  checkFile();
}

const deviceType = () => (Object.hasOwn(BOARDS, device()) ? 'esp' : 'nrf');
const picked = () => $('file').files.length > 0;
const wanted = () => releaseFile(index, device(), KINDS[deviceType()][form.elements.kind.value]);

/** What step 2 says about the file from the website. */
function showRelease() {
  $('unpick').hidden = !index || !picked();
  if (!index) return;
  const name = wanted();
  const own = picked();
  $('kinds').hidden = own || !device();
  let text = 'Choose your device first. The page then gets its firmware.';
  if (own) text = 'Using your own file.';
  else if (name) text = `Version ${index.version}: ${name}. It is downloaded when you make the file.`;
  else if (device()) text = 'This website has no file for this choice. Choose a file yourself below.';
  // Only on a change, so that a screen reader says it once.
  if ($('release').textContent === text) return;
  show('release', text);
  if (!own && device() && !name) $('own').open = true;
}

function checkFile() {
  if (!image) return setError('file', unreadable);
  const name = setup.DEVICES[device()]?.name;
  const wrong = name ? setup.wrongFile(image, device()) : null;
  setError('file', wrong ?? '');
  let board = image.board
    ? `Going by its name it is for a ${setup.DEVICES[image.board].name}.`
    : `The file name does not say which device it is for. Check yourself that it is for your ${name ?? 'device'}.`;
  if (wrong) board = '';
  const old = image.settings ? ' It already has settings. They will be replaced.' : '';
  show('file-note', `Recognised: ${image.what}. ${board}${old}`);
}

function preview() {
  showRelease();
  const name = [...$('name').value.trim()];
  show('sign', (name.length > 22 ? `${name.slice(0, 21).join('')}…` : name.join('')) || 'Your repeater');
  const picked = setup.countries(profiles)[country()];
  for (const part of document.querySelectorAll('[data-country]')) part.hidden = part.dataset.country !== country();
  show('radio-note', setup.describeRadio(picked.settings));
  show('abroad', abroad(country(), $('lat').value, $('lon').value));
  $('room-fields').hidden = !$('room').checked;
  const paste = setup.parsePaste($('paste').value);
  const wrong = paste.errors.length > 0;
  setError('paste', wrong ? `${paste.errors.join('\n')}\nNothing from this text is used. Correct it or empty the field.` : '');
  show('regions', wrong ? '' : setup.describeRegions(setup.regionsFor(picked, paste)));
  show('unfinished', !wrong && paste.unfinished ? "The text does not end with 'region save'. Check that you copied all of it." : '');
  // A filled field wins over the paste.
  const fields = { 'owner.info': 'owner', 'advert.interval': 'advert', 'flood.advert.interval': 'floodAdvert' };
  const also = Object.entries(paste.settings)
    .filter(([key]) => !(fields[key] && $(fields[key]).value.trim()))
    .map(([key, value]) => `${key} = ${value}`);
  show('also', !wrong && also.length ? `Also sets: ${also.join(', ')}.` : '');
  $('ignored').hidden = wrong || !paste.ignored.length;
  $('ignored').querySelector('ul').replaceChildren(
    ...paste.ignored.map((line) => Object.assign(document.createElement('li'), { textContent: line })),
  );
  const power = describePower(setup.DEVICES[device()], country(), {
    output: $('power').value,
    antenna: $('antenna').value,
    pasted: wrong ? undefined : paste.settings['radio.tx_power_dbm'],
  });
  show('power-note', power.note);
  show('radiated', power.radiated);
  show('over', power.warning);
  for (const [field, key] of [['advert', 'advert.interval'], ['floodAdvert', 'flood.advert.interval']]) {
    $(field).placeholder = paste.settings[key] ?? picked.settings[key] ?? profileDefault(key);
  }
}

const profileDefault = (key) =>
  profiles['defaults.conf'].split('\n').find((line) => line.startsWith(`${key}=`))?.slice(key.length + 1) ?? '';

async function choose() {
  const turn = ++chosen;
  const file = $('file').files[0];
  image = undefined;
  unreadable = '';
  setError('file');
  show('file-note', file ? 'Reading…' : '');
  if (!file) return;
  try {
    // Far larger than any firmware: don't read a film into memory.
    if (file.size > 32 * 1024 * 1024) throw new Error('This file is too big to be firmware.');
    const bytes = new Uint8Array(await file.arrayBuffer());
    const settings = await readSettings(bytes);
    if (turn !== chosen) return;
    image = { bytes, settings, ...setup.recognise(bytes, file.name) };
    checkFile();
  } catch (error) {
    if (turn !== chosen) return;
    show('file-note', '');
    unreadable = error.message;
    setError('file', unreadable);
  }
}

/** Puts our commands for the Dutch regions in the field, unless the owner typed there. */
function suggestRegions() {
  const field = $('paste');
  if (field.value.trim() && field.value !== suggested) {
    show('suggest-note', 'The commands field has your own text. Empty it first, then try again.');
    return;
  }
  const answers = { place: $('place').value, lat: $('lat').value, lon: $('lon').value };
  const { text, note, error } = suggest(answers, setup.countries(profiles).nl.regions);
  show('suggest-note', error ?? note);
  // After an error an earlier suggestion would be for the wrong place.
  suggested = field.value = text ?? '';
  forget();
  clearProblems();
  preview();
}

/** The settings text, or `null` after showing what is wrong. `file` is whether it needs a firmware file. */
function check(file = true) {
  const answers = { country: country(), device: device() };
  for (const id of TEXTS) answers[id] = $(id).value;
  for (const id of CHECKS) answers[id] = $(id).checked;
  const { text, errors } = setup.buildSettings(profiles, answers);
  for (const id of [...TEXTS, 'device']) if (id !== 'paste') setError(id, errors[id]);
  preview();
  checkFile();
  if (!file) setError('file');
  else if (picked() ? !image : device() && !wanted()) setError('file', unreadable || 'Choose the firmware file first.');
  const bad = form.querySelector('[aria-invalid=true]');
  if (!bad) return text;
  show('form-error', 'Something is not right yet. Look at the red text above.');
  for (const part of [$('more'), $('own')]) if (part.contains(bad)) part.open = true;
  bad.focus();
  return null;
}

/** The file from the website, or `undefined` after saying why not. */
async function getRelease(name) {
  if (fetched.has(name)) return fetched.get(name);
  $('make').disabled = true;
  show('busy', `Downloading ${name}…`);
  try {
    const kind = KINDS[deviceType()][form.elements.kind.value];
    const got = await publishedFile(fetch, INDEX, index, name, device(), kind);
    // A newly read index replaces the old one: step 2 and a next try follow it.
    if (got.index !== index) {
      index = got.index;
      showRelease();
    }
    if (!got.file) throw new Error('no published file');
    const { name: gotName, bytes } = got.file;
    const file = { bytes, name: gotName, settings: await readSettings(bytes), ...setup.recognise(bytes, gotName) };
    if (!gotName.endsWith(`${file.suffix}.${file.ext}`)) throw new Error('not what its name says');
    fetched.set(gotName, file);
    return file;
  } catch {
    show(
      'download-error',
      `${name} could not be downloaded. Check your internet connection and try again. ` +
        'You can also download the file yourself and choose it under step 2.',
    );
    $('own').open = true;
    $('retry').hidden = false;
    $('retry').focus();
  } finally {
    $('make').disabled = false;
    show('busy', '');
  }
}

async function apply() {
  clearProblems();
  const text = check(false);
  if (text === null) return;
  form.inert = true;
  try {
    const port = await navigator.serial.requestPort();
    show('apply-status', 'Sending the settings…');
    await applySettings({
      port,
      text,
      regions: setup.parsePaste($('paste').value).regions !== null,
      model: setup.DEVICES[device()].model,
      onProgress: (part) => show('apply-status', `Sending the settings… ${Math.floor(part * 100)}%`),
    });
    show('apply-status', 'The repeater saved the settings and restarts with them.');
  } catch (error) {
    show('apply-status', '');
    show('apply-error', error.name === 'NotFoundError' ? 'No port was chosen.' : error.message);
  } finally {
    form.inert = false;
  }
}

function clearProblems() {
  show('form-error', '');
  show('apply-status', '');
  show('apply-error', '');
  show('download-error', '');
  $('retry').hidden = true;
}

async function make(event) {
  event.preventDefault();
  // Enter in a field submits, also while the button is off.
  if ($('make').disabled) return;
  forget();
  clearProblems();
  let text = check();
  if (text === null) return;
  let file = image;
  if (!picked()) {
    file = await getRelease(wanted());
    if (!file) return;
    // The form stays usable while downloading.
    if (file.name !== wanted() || picked()) {
      show('form-error', 'The choice of file changed while downloading. Press the button again.');
      return;
    }
    text = check();
    if (text === null) return;
  }
  try {
    const filled = await fillSettings(file.bytes, text);
    const name = setup.downloadName(file, $('name').value);
    url = URL.createObjectURL(new Blob([filled], { type: 'application/octet-stream' }));
    Object.assign($('again'), { href: url, download: name });
    $('again').click();
    show('done-name', `File name: ${name}`);
    offerInstall({ ...file, bytes: filled }, name);
    offerWifi({ ...file, bytes: filled });
    $('done').hidden = false;
    $('done').focus();
  } catch (error) {
    show('form-error', error.message);
  }
}

try {
  const texts = await Promise.all(
    setup.PROFILE_FILES.map(async (name) => {
      const response = await fetch(new URL(`../profiles/${name}`, import.meta.url));
      if (!response.ok) throw new Error(`profiles/${name}: ${response.status}`);
      return [name, await response.text()];
    }),
  );
  profiles = Object.fromEntries(texts);
  index = await loadIndex(fetch, INDEX);
  if (index) {
    $('release').hidden = false;
    $('own').open = false;
    $('own').querySelector('summary').hidden = false;
  }
  listDevices();
  $('places').replaceChildren(...places.map((place) => new Option(label(place))));
  $('suggest').addEventListener('click', suggestRegions);
  // Enter would make the file.
  $('place').addEventListener('keydown', (event) => {
    if (event.key !== 'Enter') return;
    event.preventDefault();
    suggestRegions();
  });
  show(
    'lowVoltage-text',
    `Low-voltage protection: sleep below ${profileDefault('lowvoltage.sleep')} V and wake above ` +
      `${profileDefault('lowvoltage.wake')} V. Only for a board that runs on a battery, such as with a solar panel.`,
  );
  $('file').addEventListener('change', () => { choose(); preview(); });
  $('unpick').addEventListener('click', () => {
    $('file').value = '';
    choose();
    preview();
    $('release').scrollIntoView({ block: 'nearest' });
    $('own').querySelector('summary').focus();
  });
  form.addEventListener('input', (event) => {
    forget();
    clearProblems();
    if (event.target.name === 'device') pickDevice();
    else if (Object.hasOwn(setup.defaultsFor(device()), event.target.id)) changed.add(event.target.id);
    // Dutch regions must not stay behind in a repeater for another country.
    if (event.target.name === 'country' && country() !== 'nl' && $('paste').value === suggested) $('paste').value = '';
    preview();
  });
  form.addEventListener('submit', make);
  $('apply').addEventListener('click', apply);
  $('apply').hidden = !('serial' in navigator);
  $('apply-browser').hidden = !$('apply').hidden;
  pickDevice();
  preview();
  $('loading').hidden = true;
  form.hidden = false;
  // The browser may bring back the file after a reload.
  choose();
} catch (error) {
  show('loading', `The page could not load the settings of the countries (${error.message}). Serve the whole repository, not only the tools folder.`);
}
