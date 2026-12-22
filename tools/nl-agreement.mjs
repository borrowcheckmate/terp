// How well the computed regions agree with the community's list, run by
// `cargo xtask nl-agreement`. Their list is read from a file and never kept in
// the repository.

import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

import { called, municipalityName, names, plain, regionsAt } from './nl-regions.mjs';

/**
 * The shares below which the check fails, as measured in
 * https://github.com/borrowcheckmate/terp/issues/121: our province is their
 * first one, our nearest city region is one of theirs, or their first one, and
 * how many of their city regions we give. The last one was 92% on the sample of
 * 400 places there and is 91% on the whole list.
 */
const AT_LEAST = { province: 1, hub: 0.95, firstHub: 0.91, hubsFound: 0.9 };

/** The rows of the wiki table: 13 cells, from the place to the place's code. */
export function parseList(text) {
  return text
    .split('\n|-')
    .map((block) =>
      block
        .split('\n')
        .filter((line) => line.startsWith('| '))
        .join(' ')
        .slice(2)
        .split('||')
        .map((cell) => cell.replace(/<\/?code>/g, '').trim()),
    )
    .filter((cells) => cells.length === 13)
    .map((cells) => ({
      name: cells[0],
      municipality: cells[1],
      provinces: cells.slice(3, 6).filter(Boolean),
      hubs: cells.slice(6, 10).filter(Boolean),
      group: cells[10] || null,
      municipalityCode: cells[11] || null,
      town: cells[12] || null,
    }));
}

const short = (municipality) => plain(municipality.replace(/ \(.*/, ''));

export function compare(list) {
  const count = {
    rows: list.length, found: 0, province: 0, hub: 0, firstHub: 0, hubRight: 0, hubMissed: 0, hubExtra: 0,
    neighbourRight: 0, neighbourMissed: 0, neighbourExtra: 0, group: 0, municipality: 0, town: 0, towns: 0,
    most: 0,
  };
  for (const row of list) {
    const name = row.name === 'Den Haag' ? "'s-Gravenhage" : row.name;
    const here = called(name).filter((found) => short(municipalityName(found)) === short(row.municipality));
    // "Bergen (NH)" and "Bergen L" are two places in two municipalities "Bergen".
    const place = here.find((found) => plain(found.name) === plain(name)) ?? here[0];
    if (!place) continue;
    count.found += 1;
    const ours = regionsAt(place, place);
    const provinces = ours.provinces.map((province) => `nl-${province}`);
    count.province += provinces[0] === row.provinces[0];
    count.hub += row.hubs.includes(ours.hubs[0]);
    count.firstHub += ours.hubs[0] === row.hubs[0];
    for (const [kind, mine, theirs] of [
      ['hub', ours.hubs, row.hubs],
      ['neighbour', provinces.slice(1), row.provinces.slice(1)],
    ]) {
      count[`${kind}Right`] += mine.filter((code) => theirs.includes(code)).length;
      count[`${kind}Extra`] += mine.filter((code) => !theirs.includes(code)).length;
      count[`${kind}Missed`] += theirs.filter((code) => !mine.includes(code)).length;
    }
    count.group += ours.group === row.group;
    count.municipality += ours.municipality === row.municipalityCode;
    if (row.town) {
      count.towns += 1;
      count.town += ours.town === row.town;
    }
    count.most = Math.max(count.most, names(ours).length);
  }
  return count;
}

function report(count) {
  const share = (part, of) => `${part} of ${of} (${((100 * part) / of).toFixed(1)}%)`;
  const { found } = count;
  const hubs = count.hubRight + count.hubMissed;
  console.log(`Their places found in our table: ${share(found, count.rows)}
Province is their first one:     ${share(count.province, found)}
Nearest city region is theirs:   ${share(count.hub, found)}
Nearest is their first:          ${share(count.firstHub, found)}
City regions of theirs we give:  ${share(count.hubRight, hubs)}; ${count.hubExtra} extra
Neighbouring provinces:          ${count.neighbourRight} right, ${count.neighbourMissed} missed, ${count.neighbourExtra} extra
Group (nl-noord or none):        ${share(count.group, found)}
Municipality code:               ${share(count.municipality, found)}
Place code, where they have one: ${share(count.town, count.towns)}
Most names suggested:            ${count.most}`);
  const got = {
    province: count.province / found,
    hub: count.hub / found,
    firstHub: count.firstHub / found,
    hubsFound: count.hubRight / hubs,
  };
  const low = Object.entries(AT_LEAST).filter(([key, least]) => !(got[key] >= least));
  for (const [key, least] of low) console.error(`${key} is below ${least * 100}%`);
  if (low.length || found < 0.95 * count.rows) process.exitCode = 1;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  report(compare(parseList(readFileSync(process.argv[2], 'utf8'))));
}
