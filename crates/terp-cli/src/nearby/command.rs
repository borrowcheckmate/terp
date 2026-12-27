//! `terp nearby`, as typed: its options, the companion's connection and the
//! password prompt.

use std::io::{BufRead, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use super::{Firmware, Request, Stamp, details, login, logout, run, status};
use crate::bluetooth::Radio;
use crate::companion::{Companion, Stream, Transport};

/// How to use it.
pub const USAGE: &str =
    "Usage: terp nearby <repeater> [--ble [name] | --serial <port> | --tcp <host:port>]
                   [--status [--details] | --out <folder> --firmware <file>-dfu-ota.zip]";

/// Reads a `-dfu-ota.zip` for [`Request::firmware`].
pub fn load(file: &str) -> Result<Firmware, String> {
    let zip = std::fs::read(file).map_err(|e| format!("Can't read {file}: {e}"))?;
    let name = Path::new(file)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(file);
    let package = crate::package::read(&zip)
        .map_err(|e| format!("{name} is damaged or not a DFU package: {e}"))?;
    Ok((name.to_owned(), package.bin, package.dat))
}

/// Runs `terp nearby` with the arguments after `nearby`.
pub fn main(args: &[String]) -> Result<(), String> {
    let (mut repeater, mut via, mut out, mut firmware) =
        (None, ("--ble", None), ".".to_owned(), None);
    let (mut only_status, mut in_detail) = (false, false);
    let mut rest = args.iter().peekable();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--ble" => via = ("--ble", rest.next_if(|a| !a.starts_with("--")).cloned()),
            "--serial" | "--tcp" => {
                via = (
                    if arg == "--tcp" { "--tcp" } else { "--serial" },
                    Some(rest.next().ok_or(USAGE)?.clone()),
                )
            }
            "--status" => only_status = true,
            "--details" => in_detail = true,
            "--out" => out = rest.next().ok_or(USAGE)?.clone(),
            "--firmware" => firmware = Some(rest.next().ok_or(USAGE)?.clone()),
            other if !other.starts_with("--") && repeater.is_none() => {
                repeater = Some(other.to_owned())
            }
            _ => return Err(USAGE.into()),
        }
    }
    let repeater = repeater.ok_or(USAGE)?;
    if (only_status && firmware.is_some()) || (in_detail && !only_status) {
        return Err(USAGE.into());
    }
    let firmware = firmware.as_deref().map(load).transpose()?;
    let request = Request {
        repeater: &repeater,
        out: Path::new(&out),
        firmware,
    };
    let radio = Radio::new();
    let reach = |e: String| format!("Can't reach the companion: {e}");
    let link: Box<dyn Transport> = match via {
        ("--tcp", Some(address)) => {
            let stream = TcpStream::connect(&address).map_err(|e| reach(e.to_string()))?;
            stream
                .set_read_timeout(Some(Duration::from_millis(100)))
                .map_err(|e| e.to_string())?;
            Box::new(Stream::new(stream))
        }
        ("--serial", Some(port)) => {
            let serial = serialport::new(&port, 115_200)
                .timeout(Duration::from_millis(100))
                .open()
                .map_err(|e| reach(e.to_string()))?;
            Box::new(Stream::new(serial))
        }
        (_, name) => Box::new(
            radio
                .as_ref()
                .map_err(|e| reach(e.clone()))?
                .companion(name.as_deref())
                .map_err(reach)?,
        ),
    };
    let mut companion = Companion::start(link).map_err(reach)?;
    if only_status {
        let mut on = login(&mut companion, &repeater, &mut ask_password, &mut say)?;
        let looked = status(&mut companion, &mut on, &mut say, &mut ()).and_then(|lines| {
            lines.iter().for_each(|line| say(line));
            if in_detail {
                say("");
                let lines = details(&mut companion, &mut on, &mut say, &mut ())?;
                lines.iter().for_each(|line| say(line));
            }
            Ok(())
        });
        logout(&mut companion, &on);
        return looked;
    }
    match radio {
        Ok(mut air) => run(
            &mut companion,
            &request,
            &mut ask_password,
            &mut say,
            &mut air,
            &Stamp::now(),
            &mut (),
        ),
        Err(e) if request.firmware.is_some() => Err(format!("Bluetooth isn't available: {e}")),
        // Reading needs no Bluetooth here; only the update does.
        Err(_) => run(
            &mut companion,
            &request,
            &mut ask_password,
            &mut say,
            &mut NoAir,
            &Stamp::now(),
            &mut (),
        ),
    }
}

fn say(text: &str) {
    println!("{text}");
}

/// Asks the password without showing it, where the terminal lets `stty` do that.
fn ask_password(prompt: &str) -> String {
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    let hidden = cfg!(unix)
        && std::process::Command::new("stty")
            .arg("-echo")
            .stdin(std::process::Stdio::inherit())
            .status()
            .is_ok_and(|s| s.success());
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    if hidden {
        let _ = std::process::Command::new("stty")
            .arg("echo")
            .stdin(std::process::Stdio::inherit())
            .status();
        println!();
    }
    line.trim_end_matches(['\r', '\n']).to_owned()
}

impl Transport for Box<dyn Transport> {
    fn send(&mut self, frame: &[u8]) -> Result<(), String> {
        (**self).send(frame)
    }
    fn recv(&mut self, within: Duration) -> Result<Option<Vec<u8>>, String> {
        (**self).recv(within)
    }
    fn reconnect(&mut self) -> Result<(), String> {
        (**self).reconnect()
    }
}

/// Without Bluetooth, for reading only.
struct NoAir;

impl super::Air for NoAir {
    fn ready(&mut self) -> Result<(), String> {
        Err("Bluetooth isn't available.".into())
    }
    fn hand_over(&mut self, _: Option<&str>, _: &mut dyn FnMut(&str)) -> Result<(), String> {
        self.ready()
    }
    fn install(
        &mut self,
        _: &[u8],
        _: &[u8],
        _: Option<&str>,
        _: &mut dyn FnMut(&str),
        _: &mut dyn FnMut(usize, usize),
    ) -> Result<(), String> {
        self.ready()
    }
    fn pause(&mut self, _: Duration) {}
}
