//! How the simulated repeater is doing: its statistics, what it answers to the
//! questions about them, and its neighbours.

use std::collections::BTreeMap;

use super::{KEY_B, Repeater};

/// `RepeaterStats` after the battery, as a current firmware fills it.
pub(super) fn stats() -> Vec<u8> {
    let short = |v: i16| v.to_le_bytes().to_vec();
    let long = |v: u32| v.to_le_bytes().to_vec();
    [
        short(2),      // send queue
        short(-112),   // noise floor
        short(-87),    // last RSSI
        long(1234),    // received
        long(567),     // sent
        long(723),     // airtime sent, s
        long(273_906), // uptime, s
        long(500),     // sent flood
        long(67),      // sent direct
        long(1000),    // received flood
        long(234),     // received direct
        short(0),      // error events
        short(30),     // last SNR times 4
        short(9),      // direct duplicates
        short(80),     // flood duplicates
        long(3720),    // airtime received, s
        long(3),       // receive errors
    ]
    .concat()
}

/// As Terp words them, with one neighbour: the other repeater of the tests.
pub(super) fn diagnostics() -> BTreeMap<String, String> {
    let neighbour = &KEY_B[..8];
    let neighbours =
        format!("Neighbours: count=1\nNeighbour: hash={neighbour} rssi=-90 snr=7.5 packets=3\n");
    [
        ("selftest", "OK"),
        ("neighbours", &neighbours),
        (
            "stats-forward",
            r#"{"floods":500,"routed":67,"region":12,"hops":340,"loops":0,"queue_full":0,"paused":0,"other":1}"#,
        ),
        (
            "stats-delivery",
            r#"{"resent":2,"arrived_after_resend":1,"floods_resent":9,"floods_arrived_after_resend":1,"skipped":30}"#,
        ),
        (
            "stats-filter",
            r#"{"malformed":0,"age":0,"blocked":0,"rate":4,"gate":0}"#,
        ),
        (
            "stats-adverts",
            r#"{"node_limit":5,"not_newer":0,"new_limit":0}"#,
        ),
        ("get bat.gate.status", "> on, repeating, 4012 mV"),
        (
            "get dc.gate.status",
            "> duty 1%, shed 0%, heard 3%, quiet for 60 s, gate on, gated 0",
        ),
        (
            "get room.status",
            "> closed, key 11111111, members 0, posts 0, received 0, sent 0",
        ),
        ("clock", "Clock: 1798365600 (from the mesh)"),
    ]
    .into_iter()
    .map(|(command, answer)| (command.to_owned(), answer.to_owned()))
    .collect()
}

/// A neighbour: the start of its key, seconds since heard, SNR times four.
pub(crate) type Heard = ([u8; 4], u32, i8);

impl Repeater {
    /// The answer to a binary request after the tag, if it gives one.
    pub(super) fn answer_request(&mut self, request: &[u8]) -> Option<Vec<u8>> {
        let answer = match request[0] {
            1 => {
                self.asked.push("status".into());
                (self.deaf_to != "status").then(|| {
                    [self.battery_mv.to_le_bytes().to_vec(), self.stats.clone()].concat()
                })?
            }
            6 => {
                self.asked.push("neighbours request".into());
                let [version, count, low, high, order, prefix] = request[1..7].try_into().unwrap();
                assert_eq!((version, order, prefix), (0, 0, 4), "newest first");
                let from = usize::from(u16::from_le_bytes([low, high]));
                let deaf = self.deaf_to == "neighbours request"
                    || (from > 0 && self.deaf_to == "more neighbours");
                let neighbours = self.neighbours.as_ref().filter(|_| !deaf)?;
                // As many as fit in 130 bytes.
                let page: Vec<&Heard> = neighbours
                    .iter()
                    .skip(from)
                    .take(usize::from(count).min(130 / 9))
                    .collect();
                let mut answer = (neighbours.len() as u16).to_le_bytes().to_vec();
                answer.extend((page.len() as u16).to_le_bytes());
                for (key, ago, quarters) in page {
                    answer.extend(key);
                    answer.extend(ago.to_le_bytes());
                    answer.push(*quarters as u8);
                }
                // Encrypted in blocks of 16 with the tag in front, so padded.
                answer.resize((answer.len() + 4).next_multiple_of(16) - 4, 0);
                answer
            }
            _ => return None,
        };
        self.admin.then_some(answer)
    }
}
