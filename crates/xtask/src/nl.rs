//! The table of Dutch places that the setup page computes regions from, and
//! the check of those regions against the community's list.
//!
//! Sources of the table, all fetched with `curl`:
//! - woonplaatsen with their centre and municipality: PDOK Locatieserver
//!   (BAG, public domain);
//! - the safety region of a municipality: CBS "Gebieden in Nederland" (CC BY 4.0);
//! - place codes: GeoNames (CC BY 4.0), which needs `unzip`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

use crate::{root, run, write};

const PDOK: &str = "https://api.pdok.nl/bzk/locatieserver/search/v3_1/free?q=*&fq=type:woonplaats\
    &wt=xml&rows=100&sort=woonplaatscode+asc\
    &fl=woonplaatsnaam,centroide_ll,gemeentecode,gemeentenaam,provincieafkorting";
/// The table of the current year: its number changes every January.
const CBS: &str = "https://opendata.cbs.nl/ODataApi/odata/86247NED/TypedDataSet\
    ?$select=Code_1,Code_48&$format=json";
/// The `unlc` rows of this one give the code of a place by its GeoNames number.
const CODES: &str = "https://download.geonames.org/export/dump/alternatenames/NL.zip";
/// The names and positions of those numbers.
const GEONAMES: &str = "https://download.geonames.org/export/dump/NL.zip";
const LIST: &str = "https://meshwiki.nl/index.php?title=Lijst_van_regio%27s&action=raw";

/// The community's code of a safety region, by CBS number from `VR01` on.
const SAFETY_REGIONS: [&str; 25] = [
    "hvdg", "vrf", "vrd", "vrij", "vrt", "vnog", "vggm", "vrgz", "vru", "vrnhn", "vrzw", "vrk",
    "vraa", "vrgv", "vrh", "vrhm", "vrr", "vrzhz", "vrz", "vrmwb", "vrbn", "vrbzo", "vrln", "vrzl",
    "vrfl",
];

/// Codes in use for municipalities that GeoNames doesn't give for the place with
/// their name, by CBS number.
const MUNICIPALITY_CODES: &[(&str, &str)] = &[
    ("0072", "har"),
    ("0085", "ool"),
    ("0086", "out"),
    ("0093", "tsl"),
    ("0096", "vll"),
    ("0164", "hgl"),
    ("0373", "bgn"),
    ("0394", "hmm"),
    ("0437", "odr"),
    ("0498", "hkp"),
    ("0502", "cpi"),
    ("0518", "hag"),
    ("0575", "ndw"),
    ("0654", "bor"),
    ("0737", "bgu"),
    ("0765", "pek"),
    ("0820", "ngn"),
    ("0848", "sbr"),
    ("0852", "wtl"),
    ("0888", "zak"),
    ("0893", "brx"),
    ("0944", "mok"),
    ("0994", "vlb"),
    ("1509", "oat"),
    ("1581", "drb"),
    ("1586", "opt"),
    ("1719", "drm"),
    ("1729", "gpn"),
    ("1734", "qcu"),
    ("1740", "nbw"),
    ("1773", "obk"),
    ("1859", "kll"),
    ("1891", "dtu"),
    ("1895", "owi"),
    ("1896", "gnm"),
    ("1900", "snk"),
    ("1931", "shh"),
    ("1942", "bss"),
    ("1945", "zat"),
    ("1948", "veg"),
    ("1949", "frk"),
    ("1950", "vwd"),
    ("1952", "hgz"),
    ("1954", "nth"),
    ("1959", "wcm"),
    ("1960", "gdm"),
    ("1961", "van"),
    ("1963", "obl"),
    ("1966", "les"),
    ("1969", "zui"),
    ("1970", "dok"),
    ("1978", "gie"),
    ("1979", "dzl"),
    ("1980", "hhw"),
    ("1982", "cuy"),
    ("1991", "ude"),
    ("1992", "hsl"),
];

fn fetch(url: &str, name: &str) -> Result<PathBuf, String> {
    let dir = root().join("target/nl");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(name);
    run(Command::new("curl")
        .args(["--fail", "--silent", "--show-error", "--location", "-o"])
        .arg(&file)
        .arg(url))?;
    Ok(file)
}

fn download(url: &str, name: &str) -> Result<String, String> {
    let file = fetch(url, name)?;
    std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))
}

/// `NL.txt` out of a GeoNames archive.
fn unzipped(url: &str, name: &str) -> Result<String, String> {
    let out = Command::new("unzip")
        .arg("-p")
        .arg(fetch(url, name)?)
        .arg("NL.txt")
        .output()
        .map_err(|e| format!("can't run unzip: {e}"))?;
    if !out.status.success() {
        return Err(format!("unzip of {name} failed: {}", out.status));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("{name}: {e}"))
}

fn unescape(text: &str) -> String {
    text.replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The value of `name` in one `<doc>` of a PDOK answer.
fn field(doc: &str, name: &str) -> Result<String, String> {
    let start = format!("<str name=\"{name}\">");
    doc.split_once(&start)
        .and_then(|(_, rest)| rest.split_once("</str>"))
        .map(|(value, _)| unescape(value))
        .ok_or(format!("a place has no {name}"))
}

/// The value of a plain string `key` in one object of a CBS answer.
fn json<'a>(object: &'a str, key: &str) -> Option<&'a str> {
    let (_, rest) = object.split_once(&format!("\"{key}\":\""))?;
    Some(rest.split_once('"')?.0.trim())
}

/// A name without case, accents and punctuation, to match two sources.
fn plain(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ï' | 'î' => 'i',
            'ó' | 'ö' | 'ô' => 'o',
            'ú' | 'ü' | 'û' => 'u',
            _ => c,
        })
        .filter(char::is_ascii_alphanumeric)
        .collect()
}

fn km(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0) * 111.0).hypot((a.1 - b.1) * 68.0)
}

/// A place that has a code.
struct Coded {
    names: Vec<String>,
    at: (f64, f64),
    code: String,
}

/// The places with a code: `codes` has the `unlc` rows, `geonames` the names and
/// positions of their numbers.
fn coded(codes: &str, geonames: &str) -> Vec<Coded> {
    let mut by_number = BTreeMap::new();
    for line in codes.lines() {
        let cells: Vec<&str> = line.split('\t').collect();
        if let [_, number, "unlc", code, ..] = cells[..]
            && let Some(code) = code.strip_prefix("NL")
        {
            by_number.entry(number).or_insert(code.to_lowercase());
        }
    }
    geonames
        .lines()
        .filter_map(|line| {
            let cells: Vec<&str> = line.split('\t').collect();
            let [number, name, ascii, others, lat, lon, ..] = cells[..] else {
                return None;
            };
            Some(Coded {
                code: by_number.get(number)?.clone(),
                names: [name, ascii]
                    .into_iter()
                    .chain(others.split(','))
                    .map(plain)
                    .collect(),
                at: (lat.parse().ok()?, lon.parse().ok()?),
            })
        })
        .collect()
}

/// The code of the closest place called `name` near `at`.
fn code_at(list: &[Coded], name: &str, at: (f64, f64)) -> String {
    let name = plain(name);
    list.iter()
        .filter(|c| c.names.contains(&name) && km(c.at, at) < 8.0)
        .min_by(|a, b| km(a.at, at).total_cmp(&km(b.at, at)))
        .map_or_else(String::new, |c| c.code.clone())
}

/// The code of `name` wherever it is, if every place of that name agrees.
fn only_code(list: &[Coded], name: &str) -> Option<String> {
    let name = plain(name);
    let mut codes = list
        .iter()
        .filter(|c| c.names.contains(&name))
        .map(|c| &c.code);
    let first = codes.next()?;
    codes.all(|code| code == first).then(|| first.clone())
}

struct Place {
    name: String,
    at: (f64, f64),
    municipality: String,
    municipality_name: String,
    province: &'static str,
}

fn places() -> Result<Vec<Place>, String> {
    let mut places = Vec::new();
    loop {
        let page = download(&format!("{PDOK}&start={}", places.len()), "places.xml")?;
        let before = places.len();
        for doc in page.split("<doc>").skip(1) {
            let point = field(doc, "centroide_ll")?;
            let mut numbers = point
                .trim_start_matches("POINT(")
                .trim_end_matches(')')
                .split(' ')
                .map(str::parse::<f64>);
            let (Some(Ok(lon)), Some(Ok(lat))) = (numbers.next(), numbers.next()) else {
                return Err(format!("not a point: {point}"));
            };
            let province = match field(doc, "provincieafkorting")?.as_str() {
                "GR" => "gr",
                "FR" => "fr",
                "DR" => "dr",
                "OV" => "ov",
                "FL" => "fl",
                "GD" => "ge",
                "UT" => "ut",
                "NH" => "nh",
                "ZH" => "zh",
                "ZL" => "ze",
                "NB" => "nb",
                "LB" => "li",
                other => return Err(format!("unknown province {other}")),
            };
            places.push(Place {
                name: field(doc, "woonplaatsnaam")?,
                at: (lat, lon),
                municipality: field(doc, "gemeentecode")?,
                municipality_name: field(doc, "gemeentenaam")?,
                province,
            });
        }
        if places.len() == before {
            return Ok(places);
        }
    }
}

/// Writes `tools/nl-places.mjs`.
pub fn places_table() -> Result<(), String> {
    let list = coded(
        &unzipped(CODES, "geonames-codes.zip")?,
        &unzipped(GEONAMES, "geonames.zip")?,
    );
    let safety: BTreeMap<String, &str> = download(CBS, "cbs.json")?
        .split('{')
        .filter_map(|object| {
            let municipality = json(object, "Code_1")?.strip_prefix("GM")?;
            let number: usize = json(object, "Code_48")?.strip_prefix("VR")?.parse().ok()?;
            Some((
                municipality.to_owned(),
                *SAFETY_REGIONS.get(number.checked_sub(1)?)?,
            ))
        })
        .collect();
    let places = places()?;
    let mut times: BTreeMap<String, u32> = BTreeMap::new();
    for place in &places {
        *times.entry(plain(&place.name)).or_default() += 1;
    }
    // Some positions are far off: a name that only one place has needs none.
    let code = |place: &Place| {
        let close = Some(code_at(&list, &place.name, place.at)).filter(|code| !code.is_empty());
        let only = times[&plain(&place.name)] == 1;
        close
            .or_else(|| only_code(&list, &place.name).filter(|_| only))
            .unwrap_or_default()
    };

    let mut municipalities = BTreeMap::new();
    for place in &places {
        municipalities.entry(&place.municipality).or_insert(place);
    }
    let mut rows = String::new();
    for (number, first) in &municipalities {
        let name = &first.municipality_name;
        // "Bergen (NH)" has the place "Bergen".
        let short = plain(name.split(" (").next().unwrap_or(name));
        let own = MUNICIPALITY_CODES.iter().find(|c| c.0 == *number);
        let own = own.map(|c| c.1.to_owned()).or_else(|| {
            let same = places
                .iter()
                .find(|p| &p.municipality == *number && plain(&p.name) == short);
            // Not every municipality has a place with its name.
            same.map(&code)
                .filter(|code| !code.is_empty())
                .or_else(|| only_code(&list, &short))
        });
        let own = own.ok_or(format!(
            "{name} ({number}) has no code: add it to MUNICIPALITY_CODES"
        ))?;
        let safety = safety
            .get(*number)
            .ok_or(format!("CBS has no safety region for {name} ({number})"))?;
        rows += &format!("{number};{name};{};{own};{safety}\n", first.province);
    }
    let mut lines = String::new();
    for place in &places {
        lines += &format!(
            "{};{:.3};{:.3};{};{}\n",
            place.name,
            place.at.0,
            place.at.1,
            place.municipality,
            code(place)
        );
    }

    let date = Command::new("date")
        .arg("+%Y-%m-%d")
        .output()
        .map_err(|e| format!("can't run date: {e}"))?;
    let date = String::from_utf8_lossy(&date.stdout);
    let table = format!(
        "// Made by `cargo xtask nl-places` on {}; don't edit.\n\
         // Places and municipalities: PDOK Locatieserver (BAG, public domain).\n\
         // Safety regions: CBS, Gebieden in Nederland (CC BY 4.0).\n\
         // Place codes: GeoNames (https://www.geonames.org), CC BY 4.0\n\
         // (https://creativecommons.org/licenses/by/4.0/).\n\n\
         // number;name;province;code;safety region\n\
         export const MUNICIPALITIES = `\n{rows}`;\n\n\
         // name;latitude;longitude;municipality;code\n\
         export const PLACES = `\n{lines}`;\n",
        date.trim()
    );
    if table.matches('`').count() != 6 || table.contains(['\\', '$']) {
        return Err("a name would break the table".into());
    }
    write(root().join("tools/nl-places.mjs"), table.as_bytes())?;
    println!(
        "tools/nl-places.mjs: {} places, {} municipalities, {} bytes",
        places.len(),
        municipalities.len(),
        table.len()
    );
    Ok(())
}

/// Compares the computed regions with the community's list, which stays in
/// `target/`. Needs Node.
pub fn agreement() -> Result<(), String> {
    download(LIST, "community-list.txt")?;
    run(Command::new("node")
        .args(["tools/nl-agreement.mjs", "target/nl/community-list.txt"])
        .current_dir(root()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_sources() {
        let doc = "<str name=\"woonplaatsnaam\">&apos;t Waar</str>";
        assert_eq!(field(doc, "woonplaatsnaam").as_deref(), Ok("'t Waar"));
        assert_eq!(json("\"Code_1\":\"GM0014  \"", "Code_1"), Some("GM0014"));
        assert_eq!(plain("Súdwest-Fryslân"), "sudwestfryslan");
    }

    #[test]
    fn takes_the_code_of_the_place_close_by() {
        let list = coded(
            "1\t10\tunlc\tNLFAR\n2\t20\tunlc\tNLNEA\n3\t30\tlink\tx\n",
            "10\tA\tA\t\t53.0\t6.0\n20\tB\tB\tA,Bee\t52.0\t5.0\n30\tC\tC\t\t52.0\t5.0\n",
        );
        assert_eq!(code_at(&list, "A", (52.0, 5.0)), "nea");
        assert_eq!(code_at(&list, "A", (53.0, 6.0)), "far");
        assert_eq!(code_at(&list, "A", (51.0, 4.0)), "");
        assert_eq!(code_at(&list, "C", (52.0, 5.0)), "");
        assert_eq!(only_code(&list, "Bee").as_deref(), Some("nea"));
        assert_eq!(only_code(&list, "A"), None);
    }
}
