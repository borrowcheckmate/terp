//! `cargo xtask`: builds the firmware files and runs the comparisons, in place
//! of a Makefile and scripts. Needs only Rust, plus `espflash` for Heltec
//! boards, a C++ compiler for the official firmware and Renode to emulate.

mod app;
mod compare;
mod emulate;
mod images;
mod licences;
mod nl;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

const USAGE: &str = "\
Usage: cargo xtask <command>

  build <board> [--profile <file>] [--version <v>]
                        Firmware files in dist/. nRF boards: rak4631, solar-p1,
                        xiao-nrf52840, heltec-t096 (.elf, .uf2, -dfu-ota.zip).
                        Heltec boards: heltec-v3, heltec-v4, heltec-wsl3
                        (-merged.bin, -upgrade.bin). A bare profile name is
                        looked up in profiles/
  flash <heltec board>  Builds and installs over USB with espflash
  app                   The desktop app for this system as one file in dist/
  licences              The licence texts of what is in the firmware, in dist/
  version               The version the files are named with
  uf2 <base> <in.bin> <out.uf2>
  dfu-package <in.bin> <out.zip>
                        The two formats on their own, for tests
  compare-mesh [commit] The simulated mesh on another commit (develop) against
                        this one, as a Markdown table
  compare-official [play|load|capacity|delivery|chart]
                        Against the official firmware on the simulated mesh
  emulate <file.uf2>... Runs firmware for the RAK4631 or Solar P1 in an emulator
                        and checks it. Needs Renode, at RENODE when it isn't
                        in the path, and a C++ compiler
  nl-places             The table of Dutch places of the setup page, from open data
  nl-agreement          The setup page's Dutch regions against the community's list
                        (needs Node)";

/// An nRF board: its binary's name and where its application starts.
const NRF: [(&str, u32); 4] = [
    ("rak4631", 0x26000),
    ("solar-p1", 0x27000),
    ("xiao-nrf52840", 0x27000),
    ("heltec-t096", 0x26000),
];
/// A Heltec board: its binary's name and flash size.
const ESP: [(&str, &str, &str); 3] = [
    ("heltec-v3", "terp-heltec_v3", "8mb"),
    ("heltec-v4", "terp-heltec_v4", "16mb"),
    ("heltec-wsl3", "terp-heltec_wsl3", "8mb"),
];

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match words.as_slice() {
        ["build", board, rest @ ..] => build(board, rest),
        ["flash", board] => flash(board),
        ["app"] => app::package(),
        ["licences"] => licences::collect(),
        ["version"] => {
            println!("{}", version());
            Ok(())
        }
        ["uf2", base, input, output] => uf2_file(base, input, output),
        ["dfu-package", input, output] => {
            read(input).and_then(|bin| write(output, &images::dfu_package(&bin, stem(input))))
        }
        ["emulate", files @ ..] if !files.is_empty() => emulate::files(files),
        ["nl-places"] => nl::places_table(),
        ["nl-agreement"] => nl::agreement(),
        ["compare-mesh"] => compare::mesh("develop"),
        ["compare-mesh", commit] => compare::mesh(commit),
        ["compare-official", rest @ ..] if rest.len() <= 1 => {
            compare::official(rest.first().copied())
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("xtask: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The root of the repository.
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Runs a command, failing when it does.
pub fn run(command: &mut Command) -> Result<(), String> {
    let status = command
        .status()
        .map_err(|e| format!("can't run {:?}: {e}", command.get_program()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{:?} failed: {status}", command.get_program()))
    }
}

fn read(path: &str) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("can't read {path}: {e}"))
}

fn write(path: impl AsRef<Path>, data: &[u8]) -> Result<(), String> {
    let path = path.as_ref();
    std::fs::write(path, data).map_err(|e| format!("can't write {}: {e}", path.display()))
}

fn stem(path: &str) -> &str {
    Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("app")
}

fn uf2_file(base: &str, input: &str, output: &str) -> Result<(), String> {
    let base = u32::from_str_radix(base.trim_start_matches("0x"), 16)
        .map_err(|_| format!("bad base {base}"))?;
    write(output, &images::uf2(&read(input)?, base)?)
}

/// `git describe` of this checkout, which the firmware also reports.
fn version() -> String {
    let out = Command::new("git")
        .args([
            "describe",
            "--tags",
            "--dirty",
            "--always",
            "--abbrev=8",
            "--match",
            "v[0-9]*",
        ])
        .current_dir(root())
        .output();
    match out {
        Ok(out) if out.status.success() && !out.stdout.trim_ascii().is_empty() => {
            String::from_utf8_lossy(out.stdout.trim_ascii()).replace('/', "-")
        }
        _ => "unknown".into(),
    }
}

/// The part of the file names that tells the profile, such as `-solar`.
fn profile_suffix(profile: &str) -> String {
    match Path::new(profile).file_stem().and_then(|s| s.to_str()) {
        Some(name) if !profile.trim().is_empty() => format!("-{}", name.replace(' ', "_")),
        _ => String::new(),
    }
}

fn build(board: &str, options: &[&str]) -> Result<(), String> {
    let (mut profile, mut version) = (String::new(), version());
    let mut rest = options.iter();
    while let Some(option) = rest.next() {
        let value = rest.next().ok_or(format!("{option} needs a value"))?;
        match *option {
            "--profile" => profile = (*value).to_owned(),
            "--version" => version = (*value).to_owned(),
            _ => return Err(format!("unknown option {option}")),
        }
    }
    let dist = root().join("dist");
    std::fs::create_dir_all(&dist).map_err(|e| e.to_string())?;
    let suffix = profile_suffix(&profile);
    if let Some((name, base)) = NRF.iter().find(|b| b.0 == board) {
        let crate_dir = root().join("crates/terp-nrf52840");
        run(Command::new("cargo")
            .args([
                "build",
                "--release",
                "--locked",
                "--bin",
                &format!("terp-{name}"),
            ])
            .current_dir(&crate_dir)
            .env("TERP_PROFILE", &profile))?;
        let elf = std::fs::read(
            crate_dir.join(format!("target/thumbv7em-none-eabi/release/terp-{name}")),
        )
        .map_err(|e| e.to_string())?;
        let bin = images::flat(&elf)?;
        let file = format!("terp-{name}{suffix}-{version}");
        write(dist.join(format!("{file}.elf")), &elf)?;
        write(dist.join(format!("{file}.uf2")), &images::uf2(&bin, *base)?)?;
        write(
            dist.join(format!("{file}-dfu-ota.zip")),
            &images::dfu_package(&bin, &format!("terp-{name}")),
        )?;
        println!("dist/{file}.elf, .uf2 and -dfu-ota.zip");
        return Ok(());
    }
    let (name, binary, size) = ESP
        .iter()
        .find(|b| b.0 == board)
        .ok_or(format!("unknown board {board}"))?;
    let crate_dir = root().join("crates/terp-esp32");
    run(Command::new("cargo")
        .args(["+esp", "build", "--release", "--bin", binary])
        .current_dir(&crate_dir)
        .env("TERP_PROFILE", &profile))?;
    let elf = format!("target/xtensa-esp32s3-none-elf/release/{binary}");
    for (kind, extra) in [
        ("merged", &["--merge", "--skip-padding"][..]),
        ("upgrade", &["--target-app-partition", "ota_0"][..]),
    ] {
        let out = dist.join(format!("terp-{name}{suffix}-{version}-{kind}.bin"));
        run(Command::new("espflash")
            .args([
                "save-image",
                "--chip",
                "esp32s3",
                "--flash-size",
                size,
                "--flash-mode",
                "dio",
                "--flash-freq",
                "40mhz",
            ])
            .args(["--partition-table", "partitions.csv"])
            .args(extra)
            .arg(&elf)
            .arg(&out)
            .current_dir(&crate_dir))?;
        println!("{}", out.strip_prefix(root()).unwrap_or(&out).display());
    }
    Ok(())
}

fn flash(board: &str) -> Result<(), String> {
    let (_, binary, _) = ESP.iter().find(|b| b.0 == board).ok_or(format!(
        "{board} is no Heltec board; install nRF boards with terp update or the .uf2"
    ))?;
    run(Command::new("cargo")
        .args(["+esp", "run", "--release", "--bin", binary])
        .current_dir(root().join("crates/terp-esp32")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_name_the_files() {
        assert_eq!(profile_suffix(""), "");
        assert_eq!(profile_suffix("profiles/solar node.conf"), "-solar_node");
        assert_eq!(profile_suffix("solar.conf"), "-solar");
    }

    #[test]
    fn every_board_has_a_binary() {
        let nrf = std::fs::read_to_string(root().join("crates/terp-nrf52840/Cargo.toml")).unwrap();
        let esp = std::fs::read_to_string(root().join("crates/terp-esp32/Cargo.toml")).unwrap();
        for (name, _) in NRF {
            assert!(nrf.contains(&format!("\"terp-{name}\"")), "{name}");
        }
        for (_, binary, _) in ESP {
            assert!(esp.contains(&format!("\"{binary}\"")), "{binary}");
        }
    }
}
