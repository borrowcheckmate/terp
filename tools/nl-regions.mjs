// A repeater's Dutch regions from where it stands, without any DOM code and
// without asking any server. The codes are those in use on the Dutch mesh; see
// https://meshwiki.nl/wiki/Regio_en_scope. The rules are our own estimate of who
// uses which, so the owner sees the result and can change it.

import { MUNICIPALITIES, PLACES } from './nl-places.mjs';

/** A place of another province this close adds that province. */
const BORDER_KM = 4;
/** A second city region is added when its city is at most this much farther. */
const SECOND_HUB = 1.2;
/** Farther than this from the middle of any place is outside the Netherlands. */
const NEAR_KM = 6;

/** The cities of the city regions: each region's code, the city and its province. */
const HUBS = `grq Groningen gr|stk Stadskanaal gr|ass Assen dr|lwr Leeuwarden fr|emm Emmen dr|hrv Heerenveen fr
hrn Hoorn nh|hhw Heerhugowaard nh|zwo Zwolle ov|alm Almelo ov|hgl Hengelo ov|dev Deventer ov|aer Almere fl
ley Lelystad fl|ame Amersfoort ut|doi Doetinchem ge|htb 's-Hertogenbosch nb|utc Utrecht ut|arn Arnhem ge
nij Nijmegen ge|oss Oss nb|ape Apeldoorn ge|ede Ede ge|dor Dordrecht zh|ams Amsterdam nh|rtm Rotterdam zh
haa Haarlem nh|lid Leiden zh|hag 's-Gravenhage zh|roo Roosendaal nb|bzm Bergen_op_Zoom nb|mdl Middelburg ze
brd Breda nb|hlm Helmond nb|ein Eindhoven nb|tlb Tilburg nb|vnr Venray li|wrt Weert li|hen Heerlen li
ven Venlo li|omd Roermond li|mst Maastricht li`;

// nl-noord: Friesland, Drenthe, Groningen and these places next to them.
const NORTH_PROVINCES = ['gr', 'fr', 'dr'];
const STEENWIJKERLAND = '1708';
const NORTH_PLACES = ['IJhorst', 'De Krim', 'Slagharen', 'Schuinesloot', 'Bant', 'Creil', 'Luttelgeest', 'Rutten'];

const PROVINCES = {
  gr: 'Groningen', fr: 'Friesland', dr: 'Drenthe', ov: 'Overijssel', fl: 'Flevoland', ge: 'Gelderland',
  ut: 'Utrecht', nh: 'Noord-Holland', zh: 'Zuid-Holland', ze: 'Zeeland', nb: 'Noord-Brabant', li: 'Limburg',
};
const ALIASES = { denhaag: 'sgravenhage', denbosch: 'shertogenbosch' };

const rows = (table) => table.trim().split('\n').map((line) => line.split(';'));
const municipalities = new Map(
  rows(MUNICIPALITIES).map(([number, name, province, code, safety]) => [number, { name, province, code, safety }]),
);
export const places = rows(PLACES).map(([name, lat, lon, number, code]) => ({
  name,
  lat: Number(lat),
  lon: Number(lon),
  number,
  code,
  province: municipalities.get(number).province,
}));

/** A name without case, accents and punctuation. */
export const plain = (name) => name.normalize('NFKD').toLowerCase().replace(/[^a-z0-9]/g, '');

/** A name without the " (NH)", " (Gld)" or " NB" that some have. */
const bare = (name) => name.replace(/ (\([A-Za-z]+\)|[A-Z]{1,2})$/, '');
const nameKey = (name) => plain(bare(name));

const named = new Map();
for (const place of places) {
  const key = nameKey(place.name);
  named.set(key, [...(named.get(key) ?? []), place]);
}

export const municipalityName = (place) => municipalities.get(place.number).name;

/** The name of a place, with its province or municipality when others share it. */
export function label(place) {
  const shared = named.get(nameKey(place.name));
  if (shared.length === 1) return place.name;
  const alone = shared.filter((other) => other.province === place.province).length === 1;
  return `${bare(place.name)} (${alone ? PROVINCES[place.province] : municipalityName(place)})`;
}

/** Every place a name may mean, with or without that. */
export const called = (name) => named.get(nameKey(name)) ?? [];

const labelled = new Map(places.map((place) => [plain(label(place)), place]));

/** The places called `text`, which may be a `label`. */
export function findPlaces(text) {
  const key = ALIASES[plain(text)] ?? plain(text);
  const exact = labelled.get(key) ?? places.find((place) => bare(place.name) !== place.name && plain(place.name) === key);
  return exact ? [exact] : (named.get(key) ?? []);
}

/** Good enough within a country as small as this one. */
const km = (a, b) => Math.hypot((a.lat - b.lat) * 111, (a.lon - b.lon) * 68);

const nearest = (at, list) =>
  list.reduce((best, place) => (km(at, place) < km(at, best) ? place : best), list[0]);

const hubs = HUBS.split(/[|\n]/).map((hub) => {
  const [code, city, province] = hub.split(' ');
  const place = named.get(plain(city.replaceAll('_', ' '))).find((found) => found.province === province);
  return { code, lat: place.lat, lon: place.lon };
});

/**
 * The regions of a repeater at `at` (`lat` and `lon`), or `null` outside the
 * Netherlands. `place` is the one it is in, if the owner named it.
 */
export function regionsAt(at, place = nearest(at, places)) {
  if (!(km(at, place) <= NEAR_KM)) return null;
  const { province } = place;
  const municipality = municipalities.get(place.number);
  const neighbours = places.filter((other) => other.province !== province && km(at, other) <= BORDER_KM);
  neighbours.sort((a, b) => km(at, a) - km(at, b));
  const [first, second] = hubs.toSorted((a, b) => km(at, a) - km(at, b));
  const close = km(at, second) <= SECOND_HUB * km(at, first) ? [first, second] : [first];
  const north =
    NORTH_PROVINCES.includes(province) || place.number === STEENWIJKERLAND || NORTH_PLACES.includes(place.name);
  return {
    place,
    provinces: [...new Set([province, ...neighbours.map((other) => other.province)])],
    hubs: close.map((hub) => `nl-${hub.code}`),
    group: north ? 'nl-noord' : null,
    municipality: `nl-${province}-${municipality.code}`,
    town: place.code ? `nl-${province}-${place.code}` : null,
    safety: `vr-${municipality.safety}`,
  };
}

/** The names of `regionsAt`, without the country's own. */
export function names(found) {
  const provinces = found.provinces.map((province) => `nl-${province}`);
  const all = [...provinces, ...found.hubs, found.group, found.municipality, found.town, found.safety];
  return [...new Set(all.filter(Boolean))];
}

/** What was typed as a location, or `null` while it isn't one. */
function location(lat, lon) {
  const [y, x] = [lat, lon].map((value) => (value.trim() ? Number(value.trim().replace(',', '.')) : NaN));
  return Number.isNaN(y) || Number.isNaN(x) ? null : { lat: y, lon: x };
}

/** A warning when the location doesn't fit the chosen country, or an empty text. */
export function abroad(country, lat, lon) {
  const at = location(lat, lon);
  if (!at) return '';
  const dutch = regionsAt(at) !== null;
  if (country === 'nl' && !dutch) return 'This location is not in the Netherlands. Check it, or choose another country in step 3.';
  if (country !== 'nl' && dutch) return 'This location is in the Netherlands. Check it, or choose the Netherlands in step 3.';
  return '';
}

/**
 * A suggestion for the place the owner typed, or else for the location: the
 * commands for the field, or why there are none. `usual` are the regions of
 * `profiles/new-repeater.conf`.
 */
export function suggest({ place = '', lat = '', lon = '' }, usual) {
  let found;
  if (place.trim()) {
    const matches = findPlaces(place);
    if (!matches.length) return { error: `No place is called "${place.trim()}". Check the spelling, or fill in the location.` };
    if (matches.length > 1) return { error: `Which one do you mean? ${matches.map(label).join(', ')}.` };
    found = regionsAt(matches[0], matches[0]);
  } else {
    const at = location(lat, lon);
    if (!at) return { error: 'Type your town or village, or fill in the location above.' };
    found = regionsAt(at);
    if (!found) return { error: 'This location is not in the Netherlands.' };
  }
  const own = Object.entries(usual)
    .filter(([key, value]) => value === 'true' && key !== 'region.*')
    .map(([key]) => key.slice('region.'.length));
  const all = [...new Set([...own, ...names(found)])];
  const commands = [
    ...all.map((name) => `region put ${name}`),
    ...all.map((name) => `region allowf ${name}`),
    `region default ${usual['region.default']}`,
    'region save',
  ];
  const province = PROVINCES[found.place.province];
  const where = label(found.place);
  return {
    text: commands.join('\n'),
    note: `Regions for ${where}${where.endsWith(`(${province})`) ? '' : `, ${province}`}. They are our own estimate: check them.`,
  };
}
