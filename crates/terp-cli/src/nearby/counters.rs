//! The counters of Terp in words: what it passed on, left out and sent again.

/// What a counter counts. One that isn't here is shown by its own name.
const WORDS: &[(&str, &str)] = &[
    // stats-forward
    ("floods", "flooded"),
    ("routed", "with a known route"),
    ("region", "from a region it doesn't serve"),
    ("hops", "past the hop limit"),
    ("loops", "that went round in circles"),
    ("queue_full", "while too much waited to be sent"),
    ("paused", "while repeating was off or the battery low"),
    ("other", "damaged or unknown"),
    // stats-filter
    ("malformed", "malformed, or padded with spaces as spam is"),
    ("age", "too old"),
    ("blocked", "on a blocked channel"),
    ("rate", "direct messages over the limit"),
    ("gate", "from other regions while it was busy"),
    // stats-adverts
    ("node_limit", "of nodes that sent too many"),
    ("not_newer", "not newer than the last one of their node"),
    ("new_limit", "of new nodes, over the limit for those"),
];

/// `None` if the answer isn't a line of counters.
pub(super) fn in_words(command: &str, answer: &str) -> Option<Vec<String>> {
    let counts = counts(answer)?;
    let count = |name| counts.iter().find(|(key, _)| *key == name).map(|c| c.1);
    let mut lines = Vec::new();
    match command {
        "stats-forward" => {
            let (passed, not): (Vec<_>, _) = counts
                .iter()
                .partition(|(key, _)| ["floods", "routed"].contains(key));
            lines = by_count(passed);
            lines.extend(by_count(not).iter().map(|line| format!("not: {line}")));
        }
        "stats-delivery" => {
            let again = |sent, which: &str, arrived| {
                let share = f64::from(arrived) * 100.0 / f64::from(sent);
                format!("sent again: {sent} {which}, {arrived} of those arrived then ({share:.0}%)")
            };
            let resent = count("resent").filter(|&n| n > 0);
            match (count("floods_resent"), resent) {
                // Terp before this counter put the floods with the others, and
                // never saw one arrive.
                (None, Some(sent)) => lines.push(format!("sent again: {sent}")),
                (Some(_), Some(sent)) => {
                    let arrived = count("arrived_after_resend")?;
                    lines.push(again(sent, "with a known route", arrived));
                }
                _ => {}
            }
            if let Some(sent) = count("floods_resent").filter(|&n| n > 0) {
                let arrived = count("floods_arrived_after_resend")?;
                lines.push(again(sent, "flooded", arrived));
            }
            if let Some(skipped) = count("skipped").filter(|&n| n > 0) {
                lines.push(format!("left out: {skipped} the neighbours already had"));
            }
        }
        _ => lines = by_count(counts.iter().collect()),
    }
    if lines.is_empty() {
        lines.push("none".into());
    }
    Some(lines)
}

/// A flat JSON object of numbers.
fn counts(answer: &str) -> Option<Vec<(&str, u32)>> {
    let list = answer.strip_prefix('{')?.strip_suffix('}')?;
    list.split(',')
        .map(|pair| {
            let (key, count) = pair.split_once(':')?;
            Some((key.trim_matches('"'), count.parse().ok()?))
        })
        .collect()
}

/// Those that happened, the most first.
fn by_count(mut counts: Vec<&(&str, u32)>) -> Vec<String> {
    counts.retain(|(_, count)| *count > 0);
    counts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let line = |(key, count): &&(&str, u32)| {
        let words = WORDS.iter().find(|(known, _)| known == key);
        let words = words.map_or_else(|| key.replace('_', " "), |(_, words)| (*words).into());
        format!("{count} {words}")
    };
    counts.iter().map(line).collect()
}
