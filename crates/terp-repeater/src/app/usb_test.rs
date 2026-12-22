//! `selftest`, `trace` and `test rx`: commands for testing a repeater on a USB
//! cable. `selftest` also answers an admin over Telnet, and over the radio in
//! one short line. `trace` and `test rx` only work on the USB console, so that
//! nobody away from the board can watch its traffic or try packets on it.
//!
//! `test rx` runs a packet through the forwarding rules with `dry` set: it
//! queues and sends nothing, and leaves the seen packets, the advert, direct
//! message and busy limits, the counters and the neighbours as they were. The
//! only state it touches is that remote logins that have expired are forgotten,
//! as the next packet heard would do.

use super::{AppContext, cli, config, radio_metrics::SnrDb, trace};
use crate::platform::{CONSOLE_LOG, Platform, Storage, storage::Error};
use alloc::{format, string::String, vec, vec::Vec};
use core::fmt::Write;
use terp_protocol::{MAX_TRANS_UNIT, Packet};

/// Nothing heard for this long is worth a look, even on a quiet mesh.
const QUIET_MS: u64 = 3_600_000;
const LOW_BATTERY_PERCENT: u8 = 20;

/// Where a command came from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum From {
    Usb,
    Telnet,
    Radio,
}

/// Answers the command if it is one of these, or returns `None`. The caller
/// has already refused it to anyone but an admin.
pub(super) async fn handle<P: Platform, S: Storage>(
    command: &str,
    context: &AppContext<P, S>,
    from: From,
) -> Option<String> {
    let mut words = command.split_ascii_whitespace();
    let first = words.next()?;
    if !matches!(
        (first, command.split_ascii_whitespace().nth(1)),
        ("selftest", None) | ("trace", _) | ("test", Some("rx"))
    ) {
        return None;
    }
    if first == "selftest" {
        let report = selftest(context).await;
        return Some(if from == From::Radio {
            report.short()
        } else {
            report.full
        });
    }
    if from != From::Usb {
        return Some(String::from("Error: only on the USB console"));
    }
    Some(match first {
        "trace" => trace_command(words.next(), words.next(), context),
        _ => {
            words.next();
            test_rx(words.next(), words.next(), words.next(), context).await
        }
    })
}

fn trace_command<P: Platform, S: Storage>(
    argument: Option<&str>,
    extra: Option<&str>,
    context: &AppContext<P, S>,
) -> String {
    match (argument, extra) {
        (None, None) => format!("> {}", if context.trace.is_on() { "on" } else { "off" }),
        (Some("on"), None) => {
            context.trace.set(true);
            String::from("OK - tracing every received packet")
        }
        (Some("off"), None) => {
            context.trace.set(false);
            String::from("OK - trace off")
        }
        _ => String::from("Error: use trace on or trace off"),
    }
}

async fn test_rx<P: Platform, S: Storage>(
    hex: Option<&str>,
    snr: Option<&str>,
    extra: Option<&str>,
    context: &AppContext<P, S>,
) -> String {
    let (Some(hex), None) = (hex, extra) else {
        return String::from("Error: use test rx <hex> [snr in dB]");
    };
    let Some(bytes) = decode_hex(hex) else {
        return format!(
            "Error: expected the packet as an even number of hex digits, at most {} bytes",
            MAX_TRANS_UNIT
        );
    };
    let snr_quarters = match snr.map(str::parse::<i8>) {
        None => 0,
        Some(Ok(db)) if (-32..=31).contains(&db) => i16::from(db) * 4,
        Some(_) => return String::from("Error: SNR is a whole number of dB, -32 to 31"),
    };
    let packet = match Packet::decode(&bytes) {
        Ok(packet) => packet,
        Err(error) => return format!("Error: the packet does not decode: {error}"),
    };
    let described = trace::describe(&packet);
    let node_hash = context.node_hash().await;
    // As `handle_rx_event` decides, without answering or learning anything.
    let verdict = if packet.route_type.is_flood()
        && (cli::is_for_this_node(&packet, context).await
            || super::room::is_for_room(&packet, context))
    {
        trace::Verdict::ForThisNode
    } else {
        super::apply_repeater_rules(context, packet, snr_quarters, &node_hash, true).await
    };
    format!(
        "{described} snr {}: {verdict}. Test only, nothing sent",
        SnrDb(snr_quarters)
    )
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    if hex.is_empty()
        || !hex.len().is_multiple_of(2)
        || hex.len() > 2 * MAX_TRANS_UNIT
        || !hex.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
        .collect()
}

#[derive(Default)]
struct Report {
    full: String,
    /// The short reasons of the warnings, for a reply over the radio.
    warnings: String,
}

impl Report {
    /// A line that is OK, or WARN with a short reason.
    fn line(&mut self, name: &str, warning: Option<String>, detail: core::fmt::Arguments<'_>) {
        let state = if warning.is_some() { "WARN" } else { "OK" };
        let _ = writeln!(self.full, "{name}: {state} {detail}");
        if let Some(warning) = warning {
            let separator = if self.warnings.is_empty() { "" } else { ", " };
            let _ = write!(self.warnings, "{separator}{warning}");
        }
    }

    /// One line, which the remote reply cuts at its length if it must.
    fn short(&self) -> String {
        if self.warnings.is_empty() {
            String::from("OK")
        } else {
            format!("WARN {}", self.warnings)
        }
    }
}

async fn selftest<P: Platform, S: Storage>(context: &AppContext<P, S>) -> Report {
    let mut output = Report::default();
    let now_ms = context.platform.now_millis();
    let status = context.status();

    let radio = &context.radio_health;
    let started = radio.started.get();
    let failed = radio.failed_starts.get();
    let resets = radio.starts.get().saturating_sub(1);
    let noise = status
        .noise_floor_dbm
        .map_or_else(|| String::from("not measured"), |dbm| format!("{dbm} dBm"));
    output.line(
        "radio",
        match (started, failed + resets) {
            (false, _) => Some(String::from("radio not started")),
            (true, 0) => None,
            (true, _) => Some(format!("radio recovered {}x", failed + resets)),
        },
        format_args!(
            "{}, {failed} failed starts, {resets} resets after errors, noise floor {noise}",
            if started { "started" } else { "not started" }
        ),
    );

    match radio.heard_at_ms.get() {
        Some(at_ms) => {
            let ago_ms = now_ms.saturating_sub(at_ms);
            output.line(
                "heard",
                (ago_ms >= QUIET_MS).then(|| format!("nothing heard for {} min", ago_ms / 60_000)),
                format_args!(
                    "last packet {} s ago, rssi {} snr {}",
                    ago_ms / 1000,
                    status.last_rssi,
                    SnrDb(status.last_snr_quarters)
                ),
            );
        }
        None => output.line(
            "heard",
            Some(String::from("nothing heard")),
            format_args!("nothing yet"),
        ),
    }

    let readings = *context.sensor_readings.borrow();
    let mut channels = String::new();
    for reading in readings.iter() {
        // The Cayenne LPP type, as `Debug` of every value would cost flash.
        let _ = write!(
            channels,
            " channel {} type {}",
            reading.channel,
            reading.value.lpp_type()
        );
    }
    output.line(
        "sensors",
        channels.is_empty().then(|| String::from("sensors: none")),
        format_args!(
            "{}",
            if channels.is_empty() {
                "no readings yet"
            } else {
                channels.trim_start()
            }
        ),
    );

    let read = {
        let mut buffer = vec![0u8; config::APP_CONFIG_MAX_LEN];
        context
            .storage
            .lock()
            .await
            .read(config::APP_CONFIG_KEY, &mut buffer)
    };
    match read {
        Ok(len) => output.line(
            "storage",
            None,
            format_args!("settings read back, {len} bytes"),
        ),
        Err(Error::NotAvailable) => output.line(
            "storage",
            Some(String::from("no storage")),
            format_args!("none, settings are lost at a restart"),
        ),
        Err(error) => output.line(
            "storage",
            Some(String::from("storage unreadable")),
            format_args!("settings unreadable: {error:?}"),
        ),
    }

    match (status.battery_millivolts, status.battery_level_percent) {
        (Some(mv), percent) => output.line(
            "battery",
            percent
                .filter(|&percent| percent < LOW_BATTERY_PERCENT)
                .map(|_| String::from("battery low")),
            format_args!(
                "{mv} mV{}",
                percent.map_or_else(String::new, |percent| format!(", {percent}%"))
            ),
        ),
        (None, _) => output.line(
            "battery",
            Some(String::from("battery: no reading")),
            format_args!("no reading"),
        ),
    }

    let up_s = status.uptime_seconds;
    output.line(
        "uptime",
        None,
        format_args!(
            "{}d {}h {}m {}s",
            up_s / 86_400,
            up_s / 3600 % 24,
            up_s / 60 % 60,
            up_s % 60
        ),
    );

    let version = context
        .with_config(|config| super::ident::ver(config.official_ident(), true))
        .await;
    output.line(
        "firmware",
        None,
        format_args!("{version} on {}", context.platform.model()),
    );

    let queues = [
        (context.inbound.len(), context.memory.inbound_queue_len),
        (context.outbound.len(), context.outbound.capacity),
        (CONSOLE_LOG.len(), CONSOLE_LOG.capacity()),
    ];
    let filling = queues
        .iter()
        .any(|&(len, capacity)| len.saturating_mul(4) >= capacity.saturating_mul(3));
    output.line(
        "queues",
        filling.then(|| String::from("queues filling")),
        format_args!(
            "inbound {}/{}, outbound {}/{}, console {}/{}",
            queues[0].0, queues[0].1, queues[1].0, queues[1].1, queues[2].0, queues[2].1
        ),
    );
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{
        config::AppConfig,
        crypto::tests::{TestPlatform, ready},
        discovery,
    };
    use crate::platform::NoStorage;

    fn context() -> AppContext<TestPlatform, NoStorage> {
        AppContext::new(
            TestPlatform,
            AppConfig::generated_defaults([1; 32]),
            NoStorage,
        )
    }

    fn run(command: &str, context: &AppContext<TestPlatform, NoStorage>) -> Option<String> {
        ready(handle(command, context, From::Usb))
    }

    fn advert(timestamp: u32) -> String {
        let sender = AppConfig::generated_defaults([2; 32]);
        let bytes = discovery::flood_advert(&sender, timestamp).unwrap();
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn other_commands_are_left_alone() {
        let context = context();
        for command in ["status", "test", "test tx 00", "selftests", "selftest now"] {
            assert_eq!(run(command, &context), None, "{command}");
        }
    }

    #[test]
    fn trace_and_test_rx_only_on_the_usb_console() {
        let context = context();
        for from in [From::Telnet, From::Radio] {
            for command in ["trace on", "trace", "test rx 1100"] {
                assert_eq!(
                    ready(handle(command, &context, from)).unwrap(),
                    "Error: only on the USB console"
                );
            }
        }
        assert!(!context.trace.is_on());
    }

    #[test]
    fn selftest_is_one_line_over_the_radio() {
        let context = context();
        let full = run("selftest", &context).unwrap();
        assert_eq!(
            ready(handle("selftest", &context, From::Telnet)).unwrap(),
            full
        );
        assert_eq!(
            ready(handle("selftest", &context, From::Radio)).unwrap(),
            "WARN radio not started, nothing heard, sensors: none, no storage, battery: no reading"
        );
        context.radio_health.started.set(true);
        context.radio_health.starts.set(4);
        context.radio_health.heard_at_ms.set(Some(0));
        context.set_battery_millivolts(Some(3900));
        assert_eq!(
            ready(handle("selftest", &context, From::Radio)).unwrap(),
            "WARN radio recovered 3x, sensors: none, no storage"
        );
    }

    #[test]
    fn selftest_says_ok_or_warn_on_each_line() {
        let context = context();
        let text = run("selftest", &context).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            [
                "radio: WARN not started, 0 failed starts, 0 resets after errors, noise floor not measured",
                "heard: WARN nothing yet",
                "sensors: WARN no readings yet",
                "storage: WARN none, settings are lost at a restart",
                "battery: WARN no reading",
                "uptime: OK 0d 0h 0m 0s",
                &*format!(
                    "firmware: OK {} on test",
                    crate::app::ident::ver(true, true)
                ),
                lines[7],
            ]
        );
        // Other tests share the console's queue.
        assert!(lines[7].starts_with("queues: OK inbound 0/1, outbound 0/1, console "));

        context.radio_health.started.set(true);
        context.radio_health.starts.set(3);
        context.radio_health.heard_at_ms.set(Some(0));
        context.set_battery_millivolts(Some(3900));
        context.set_battery_level_percent(Some(75));
        let text = run("selftest", &context).unwrap();
        assert!(text.starts_with("radio: WARN started, 0 failed starts, 2 resets after errors"));
        assert!(text.contains("heard: OK last packet 0 s ago"));
        assert!(text.contains("battery: OK 3900 mV, 75%"));
    }

    #[test]
    fn trace_is_off_until_turned_on() {
        let context = context();
        assert_eq!(run("trace", &context).unwrap(), "> off");
        run("trace on", &context);
        assert!(context.trace.is_on());
        assert_eq!(run("trace", &context).unwrap(), "> on");
        assert_eq!(
            run("trace maybe", &context).unwrap(),
            "Error: use trace on or trace off"
        );
        run("trace off", &context);
        assert!(!context.trace.is_on());
    }

    #[test]
    fn a_whole_advert_fits_on_the_console_line() {
        let context = context();
        let mut cli = cli::Cli::new();
        let mut response = None;
        for byte in format!("test rx {} -32\r", "ff".repeat(MAX_TRANS_UNIT)).bytes() {
            response = ready(cli.accept_byte(byte, &context));
        }
        let text = response.take().unwrap().text;
        assert!(
            text.starts_with("Error: the packet does not decode"),
            "{text}"
        );
        for byte in format!("test rx {}\r", advert(10)).bytes() {
            response = ready(cli.accept_byte(byte, &context));
        }
        let text = response.take().unwrap().text;
        assert!(text.ends_with("Test only, nothing sent"), "{text}");
    }

    #[test]
    fn test_rx_refuses_what_isnt_a_packet() {
        let context = context();
        let too_long = "00".repeat(MAX_TRANS_UNIT + 1);
        for hex in ["", "1", "zz", "1é", too_long.as_str()] {
            let text = run(&format!("test rx {hex}"), &context).unwrap();
            assert!(text.starts_with("Error"), "{hex}: {text}");
        }
        let text = run("test rx 11", &context).unwrap();
        assert!(
            text.starts_with("Error: the packet does not decode"),
            "{text}"
        );
        let text = run(&format!("test rx {} 99", advert(10)), &context).unwrap();
        assert_eq!(text, "Error: SNR is a whole number of dB, -32 to 31");
    }

    #[test]
    fn test_rx_says_what_would_happen_and_changes_nothing() {
        let context = context();
        let first = advert(10);
        for _ in 0..2 {
            let text = run(&format!("test rx {first} -5"), &context).unwrap();
            assert!(text.starts_with("Flood/Advert "), "{text}");
            assert!(text.contains(" snr -5.00: forward in "), "{text}");
            assert!(text.ends_with(" ms. Test only, nothing sent"), "{text}");
        }
        assert_eq!(context.outbound.len(), 0);
        let signature = Packet::decode(&decode_hex(&first).unwrap())
            .unwrap()
            .dedup_signature()
            .unwrap();
        assert!(!context.is_seen_or_pending(signature));
        assert_eq!(context.status().packets_received, 0);

        // Heard for real, it is queued, and a test of it again is a duplicate.
        let real = Packet::decode(&decode_hex(&first).unwrap()).unwrap();
        let node_hash = ready(context.node_hash());
        let verdict = ready(super::super::apply_repeater_rules(
            &context, real, 0, &node_hash, false,
        ));
        assert!(matches!(verdict, trace::Verdict::Forward { .. }));
        assert!(context.is_seen_or_pending(signature));
        let text = run(&format!("test rx {first}"), &context).unwrap();
        assert!(text.contains(": drop: duplicate."), "{text}");
    }

    #[test]
    fn test_rx_asks_the_advert_limit_without_using_it() {
        let context = context();
        let node_hash = ready(context.node_hash());
        let forward = |timestamp| {
            let packet = Packet::decode(&decode_hex(&advert(timestamp)).unwrap()).unwrap();
            let verdict = ready(super::super::apply_repeater_rules(
                &context, packet, 0, &node_hash, false,
            ));
            // The test queue holds one, so let the next one in.
            if context.outbound.take_first().is_some() {
                context.outbound.complete_current();
            }
            context.pending_forwards.borrow_mut().clear();
            verdict
        };
        for timestamp in [10, 11, 12] {
            assert!(matches!(forward(timestamp), trace::Verdict::Forward { .. }));
        }
        let refused = context.advert_limiter.borrow().refused();
        for _ in 0..2 {
            let text = run(&format!("test rx {}", advert(13)), &context).unwrap();
            assert!(
                text.contains(": drop: old or too frequent advert."),
                "{text}"
            );
        }
        assert_eq!(context.advert_limiter.borrow().refused(), refused);
        assert_eq!(
            forward(13),
            trace::Verdict::Drop("old or too frequent advert")
        );
        assert_ne!(context.advert_limiter.borrow().refused(), refused);
    }
}
