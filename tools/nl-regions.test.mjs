// node --test tools/nl-regions.test.mjs

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { describe, test } from 'node:test';

import { compare, parseList } from './nl-agreement.mjs';
import { abroad, findPlaces, label, names, places, regionsAt, suggest } from './nl-regions.mjs';
import { countries, LIMITS, parsePaste, PROFILE_FILES, regionsFor } from './setup.mjs';

const read = (name) => readFileSync(new URL(`../profiles/${name}`, import.meta.url), 'utf8');
const nl = countries(Object.fromEntries(PROFILE_FILES.map((name) => [name, read(name)]))).nl;

const at = (name) => {
  const [place, ...more] = findPlaces(name);
  assert.ok(place && !more.length, name);
  return regionsAt(place, place);
};

describe('regions of a place', () => {
  test('the codes of one place', () => {
    assert.deepEqual(names(at('Elburg')), ['nl-ge', 'nl-zwo', 'nl-ge-elb', 'vr-vnog']);
  });

  test('a place at a border gets the neighbouring provinces too', () => {
    assert.deepEqual(at('Zalk').provinces, ['ov', 'ge']);
    assert.deepEqual(at('Gorinchem').provinces, ['zh', 'ge', 'nb']);
    assert.deepEqual(at('Zwolle').provinces, ['ov']);
  });

  test('two city regions when both are about as close', () => {
    assert.deepEqual(at('Barneveld').hubs, ['nl-ede', 'nl-ame']);
    assert.deepEqual(at('Zeewolde').hubs, ['nl-aer', 'nl-ame']);
    assert.deepEqual(at('Houten').hubs, ['nl-utc']);
  });

  test('the north group', () => {
    assert.equal(at('Assen').group, 'nl-noord');
    assert.equal(at('Steenwijk').group, 'nl-noord');
    assert.equal(at('Rutten').group, 'nl-noord');
    assert.equal(at('Zwolle').group, null);
  });

  test('every place gets names a repeater holds', () => {
    const count = Object.keys(nl.regions).length;
    for (const place of places) {
      const all = names(regionsAt(place, place));
      assert.ok(all.length + count <= LIMITS.regions, place.name);
      for (const name of all) assert.match(name, /^(nl|vr)(-[a-z0-9]{2,6}){1,2}$/, place.name);
      assert.ok(all.every((name) => name.length <= LIMITS.regionName));
    }
  });

  test('a location', () => {
    assert.equal(regionsAt({ lat: 52.45, lon: 5.84 }).town, 'nl-ge-elb');
    assert.equal(regionsAt({ lat: 51.22, lon: 4.4 }), null); // Antwerp
    assert.equal(regionsAt({ lat: 0, lon: 0 }), null);
    assert.equal(regionsAt({ lat: NaN, lon: 5 }), null);
  });
});

describe('finding a place', () => {
  test('spelling, other names and shared names', () => {
    assert.equal(findPlaces('  den haag ')[0].name, "'s-Gravenhage");
    assert.equal(findPlaces('den bosch')[0].name, "'s-Hertogenbosch");
    assert.equal(findPlaces('Atlantis').length, 0);
    const both = findPlaces('Hengelo');
    assert.equal(both.length, 2);
    for (const place of both) assert.deepEqual(findPlaces(label(place)), [place]);
    assert.equal(findPlaces('Hengelo (Gld)')[0].province, 'ge');
    for (const place of places) assert.deepEqual(findPlaces(label(place)), [place], place.name);
  });
});

test('a suffix without brackets does not tell names apart', () => {
  for (const [name, full] of [['Katwijk', 'Katwijk NB'], ['Bergen', 'Bergen L'], ['Vianen', 'Vianen NB']]) {
    assert.ok(findPlaces(name).length > 1, name);
    assert.equal(findPlaces(full).length, 1, full);
    assert.equal(findPlaces(full)[0].name, full);
  }
});

test('a location that does not fit the country', () => {
  assert.equal(abroad('nl', '52.09', '5.12'), '');
  assert.equal(abroad('uk', '51.5', '-0.12'), '');
  assert.match(abroad('nl', '51,5', '-0.12'), /not in the Netherlands/);
  assert.match(abroad('nl', '5.12', '52.09'), /not in the Netherlands/);
  assert.match(abroad('uk', '52.09', '5.12'), /is in the Netherlands/);
  for (const [lat, lon] of [['', ''], ['52', ''], ['x', '5']]) assert.equal(abroad('nl', lat, lon), '');
});

describe('the suggestion', () => {
  test('is commands that the page reads', () => {
    const { text, note } = suggest({ place: 'Elburg' }, nl.regions);
    assert.match(note, /Elburg, Gelderland/);
    const paste = parsePaste(text);
    assert.deepEqual(paste.errors, []);
    assert.deepEqual(paste.ignored, []);
    assert.equal(paste.unfinished, false);
    const regions = regionsFor(nl, paste);
    for (const [key, value] of Object.entries(nl.regions)) {
      if (key !== 'region.capture') assert.equal(regions[key], value, key);
    }
    assert.equal(regions['region.nl-ge-elb'], 'true');
  });

  test('the place wins over the location, which fills in for it', () => {
    const groningen = { lat: '53,22', lon: '6.57' };
    assert.match(suggest(groningen, nl.regions).note, /Groningen/);
    assert.match(suggest({ place: 'Elburg', ...groningen }, nl.regions).note, /Elburg/);
  });

  test('says why there is none', () => {
    assert.match(suggest({ place: 'Atlantis' }, nl.regions).error, /No place/);
    assert.match(suggest({ place: 'Hengelo' }, nl.regions).error, /Which one/);
    assert.match(suggest({}, nl.regions).error, /Type your town/);
    assert.match(suggest({ lat: '52' }, nl.regions).error, /Type your town/);
    assert.match(suggest({ lat: '50.0', lon: '8.0' }, nl.regions).error, /not in the Netherlands/);
  });
});

test('the check reads a list like the community has it', () => {
  const row = (cells) => `\n|-\n| ${cells.join(' || ')}`;
  const list = parseList(
    row(['Elburg', 'Elburg', '<code>nl</code>', '<code>nl-ge</code>', '', '', '<code>nl-zwo</code>', '', '', '', '', '<code>nl-ge-elb</code>', '']) +
      row(['Nergens', 'Nergens', 'nl', 'nl-ge', '', '', 'nl-zwo', '', '', '', '', '', '']),
  );
  const count = compare(list);
  assert.equal(count.found, 1);
  assert.equal(count.province, 1);
  assert.equal(count.firstHub, 1);
  assert.equal(count.municipality, 1);
});
