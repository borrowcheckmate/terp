//! How a repeater is doing: a quick look from `RepeaterStats` of the official
//! `examples/simple_repeater/MyMesh.h`, as Terp sends them too, and the details
//! for whoever looks for a fault.

use super::{Login, QUESTIONS, Screen, Session, Stamp, is_ours, neighbours};
use crate::companion::{Companion, Contact, Transport};

const NEIGHBOURS: &str = "Neighbours";
/// What Terp is asked for the details, with a heading for each.
const TERP: &[(&str, &str)] = &[
    ("Self-test", "selftest"),
    (NEIGHBOURS, "neighbours"),
    ("Delivery", "stats-delivery"),
    ("Filtered", "stats-filter"),
    ("Adverts refused", "stats-adverts"),
    ("Battery gate", "get bat.gate.status"),
    ("Duty cycle gate", "get dc.gate.status"),
    ("Room", "get room.status"),
    ("Clock", "clock"),
];
/// The same for other firmware.
const OTHERS: &[(&str, &str)] = &[(NEIGHBOURS, "neighbors"), ("Clock", "clock")];

/// The version and the statistics of a repeater that let us in, as lines to
/// show. The status request and `ver` go over the mesh.
pub fn status<T: Transport>(
    companion: &mut Companion<T>,
    login: &mut Login,
    say: &mut dyn FnMut(&str),
    screen: &mut dyn Screen,
) -> Result<Vec<String>, String> {
    let mut session = Session {
        companion,
        login,
        say,
        screen,
        asked: 0,
        questions: QUESTIONS,
    };
    session.drain()?;
    // The request goes first: the companion stamps it with its own clock, which
    // may be behind the computer's, that commands can have.
    let stats = session.stats()?;
    let version = session.ask("ver")?;
    session.login.version = Some(version.clone());
    Ok(lines(&version, &stats))
}

/// What helps to find a fault, under headings: on Terp the self-test,
/// neighbours, counters, gates, room and clock, elsewhere the neighbours and the
/// clock. A question the repeater doesn't know is left out.
pub fn details<T: Transport>(
    companion: &mut Companion<T>,
    login: &mut Login,
    say: &mut dyn FnMut(&str),
    screen: &mut dyn Screen,
) -> Result<Vec<String>, String> {
    // From the companion's own memory, to name the neighbours.
    let contacts = companion.contacts()?;
    let mut session = Session {
        companion,
        login,
        say,
        screen,
        asked: 0,
        questions: QUESTIONS,
    };
    session.drain()?;
    session.follow_the_companion()?;
    let version = match session.login.version.clone() {
        Some(version) => version,
        None => session.ask("ver")?,
    };
    let asked = if is_ours(&version) { TERP } else { OTHERS };
    (session.asked, session.questions) = (0, asked.len());
    let mut lines = Vec::new();
    for (i, &(heading, command)) in asked.iter().enumerate() {
        session.asked = i;
        // The neighbours have a request of their own, which gives all of them.
        let listed = match heading {
            NEIGHBOURS => neighbours::list(&mut session, &contacts)?,
            _ => None,
        };
        let answer = match listed {
            Some(lines) => lines,
            None => {
                session.asked = i;
                match session.try_ask(command)? {
                    Some(answer) if unknown(&answer) => continue,
                    Some(answer) => readable(command, &answer, &contacts),
                    // Nothing heard at all: out of reach, or it forgot the login.
                    None if i == 0 => return Err(format!("No answer to '{command}'.")),
                    None => vec!["No answer.".into()],
                }
            }
        };
        lines.push(heading.to_owned());
        lines.extend(answer.iter().map(|line| format!("  {}", clean(line))));
    }
    Ok(lines)
}

/// Text from the radio can't move the cursor or worse.
fn clean(text: &str) -> String {
    text.replace(char::is_control, "")
}

/// What Terp and the official firmware answer to a question they don't have.
fn unknown(answer: &str) -> bool {
    ["CLI: unknown", "Unknown", "??"]
        .iter()
        .any(|start| answer.starts_with(start))
}

/// An answer as lines for people.
fn readable(command: &str, answer: &str, contacts: &[Contact]) -> Vec<String> {
    match command {
        "neighbours" => neighbours::from_terp(answer, contacts),
        "neighbors" => neighbours::from_official(answer, contacts),
        // Terp answers in seconds after 1970.
        "clock" => vec![match answer.strip_prefix("Clock: ") {
            Some(rest) => {
                let (seconds, source) = rest.split_once(' ').unwrap_or((rest, ""));
                // A clock that isn't set only counts from 1970.
                let unset = source
                    .strip_prefix('(')
                    .and_then(|s| s.strip_suffix(')'))
                    .filter(|s| s.starts_with("not set"));
                match (unset, seconds.parse()) {
                    (Some(unset), _) => unset.to_owned(),
                    (None, Ok(seconds)) => format!("{} UTC {source}", Stamp::at(seconds).text),
                    (None, Err(_)) => rest.to_owned(),
                }
                .trim_end()
                .to_owned()
            }
            None => answer.to_owned(),
        }],
        // The counters are a line of JSON.
        _ => match answer.strip_prefix('{').and_then(|a| a.strip_suffix('}')) {
            Some(counts) => vec![
                counts
                    .replace('"', "")
                    .replace(':', " ")
                    .replace(',', ", ")
                    .replace('_', " "),
            ],
            None => vec![answer.trim_start_matches("> ").to_owned()],
        },
    }
}

/// A field a firmware doesn't have is left out.
fn lines(version: &str, stats: &[u8]) -> Vec<String> {
    let short = |at| {
        stats
            .get(at..at + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    let signed = |at| short(at).map(|v| v as i16);
    let long = |at| {
        stats
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let uptime = long(20);
    let airtime = |secs: u32| match uptime {
        Some(up) if up > 0 => format!(
            "{} ({:.1}%)",
            duration(secs),
            f64::from(secs) * 100.0 / f64::from(up)
        ),
        _ => duration(secs),
    };
    let split = |all: u32, flood: Option<u32>, direct: Option<u32>| match (flood, direct) {
        (Some(flood), Some(direct)) => format!("{all} (flood {flood}, direct {direct})"),
        _ => all.to_string(),
    };
    let received = long(8);
    let duplicates = short(46).zip(short(44)).map(|(flood, direct)| {
        let all = u32::from(flood) + u32::from(direct);
        split(all, Some(flood.into()), Some(direct.into()))
    });
    // The answer is padded with zeros to a whole block, so a firmware without
    // the last two fields seems to have heard for no time at all.
    let heard = long(48).filter(|&secs| secs > 0 || received == Some(0));
    let signal = signed(6).filter(|&rssi| rssi != 0).map(|rssi| {
        let snr = signed(42).map_or_else(String::new, |quarters| {
            format!(", SNR {} dB", f32::from(quarters) / 4.0)
        });
        format!("RSSI {rssi} dBm{snr}")
    });
    [
        ("Version", Some(clean(version))),
        ("Uptime", uptime.map(duration)),
        // Zero is a board that doesn't measure it.
        (
            "Battery",
            short(0).filter(|&mv| mv > 0).map(|mv| format!("{mv} mV")),
        ),
        (
            "Noise floor",
            signed(4)
                .filter(|&dbm| dbm != 0)
                .map(|dbm| format!("{dbm} dBm")),
        ),
        ("Last packet", signal),
        ("Received", received.map(|n| split(n, long(32), long(36)))),
        ("Sent", long(12).map(|n| split(n, long(24), long(28)))),
        ("Duplicates", duplicates),
        ("Receive errors", heard.and(long(52)).map(|n| n.to_string())),
        ("Send queue", short(2).map(|n| n.to_string())),
        ("Airtime sent", long(16).map(airtime)),
        ("Airtime received", heard.map(airtime)),
    ]
    .into_iter()
    .filter_map(|(label, value)| Some(format!("{:<18}{}", format!("{label}:"), value?)))
    .collect()
}

/// The two largest units, such as `3 d 4 h` or `5 min 6 s`.
pub(super) fn duration(secs: u32) -> String {
    let (days, hours, minutes) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60);
    if days > 0 {
        format!("{days} d {hours} h")
    } else if hours > 0 {
        format!("{hours} h {minutes} min")
    } else if minutes > 0 {
        format!("{minutes} min {} s", secs % 60)
    } else {
        format!("{secs} s")
    }
}
