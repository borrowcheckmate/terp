//! `cargo xtask licences`: the licence texts of what is in the firmware files,
//! as one file to hand out with them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use crate::{root, write};

/// The crates that make the firmware files, each with its own lock file, and
/// their targets.
const FIRMWARE: [(&str, &str); 2] = [
    ("terp-nrf52840", "thumbv7em-none-eabi"),
    ("terp-esp32", "xtensa-esp32s3-none-elf"),
];

const INTRO: &str = "\
Licences of the software in the Terp firmware files.

Below are the licence of Terp, those of the packages it is built from, and at the
end the packages that come without a licence text. Where those give a choice, Terp
uses them under Apache-2.0, of which the text is below. A file only holds the
packages its board needs. All files also hold parts of Rust's core and alloc
libraries (MIT or Apache-2.0, https://github.com/rust-lang/rust). The -merged.bin
files start with the bootloader of ESP-IDF (Apache-2.0,
https://github.com/espressif/esp-idf).
";

/// Writes `dist/terp-licences.txt`. The name has no version, so that the
/// website doesn't take it for firmware.
pub fn collect() -> Result<(), String> {
    let own = |path: &str| {
        std::fs::read_to_string(root().join(path)).map_err(|e| format!("can't read {path}: {e}"))
    };
    let mut texts = Texts::default();
    let mut without = BTreeSet::new();
    let sources = root().join("target/licences");
    for (name, target) in FIRMWARE {
        let manifest = root().join("crates").join(name);
        let sources = sources.join(name);
        // Gives every package one known place, also those from Git.
        output(
            Command::new("cargo")
                .args(["vendor", "--locked", "--quiet", "--versioned-dirs"])
                .arg(&sources)
                .current_dir(&manifest),
        )?;
        let tree = output(
            Command::new("cargo")
                .args(["tree", "--locked", "--target", target, "--prefix", "none"])
                .args(["-e", "normal,no-proc-macro", "-f", "{p}|{l}, {r}"])
                .current_dir(&manifest),
        )?;
        for (package, licence) in packages(&tree) {
            let found = files(&sources.join(package.replace(' ', "-")))?;
            if found.is_empty() {
                without.insert(format!("{package}: {licence}"));
            }
            for text in found {
                texts.add(&package, &text);
            }
        }
    }
    let mut out = format!(
        "{INTRO}\n{}{}",
        section("Terp", &own("LICENSE")?),
        section(
            "Terp's driver of the VL53L0X",
            &own("crates/terp-i2c-sensors/LICENSE-ST")?
        ),
    );
    out += &texts.print();
    let without: Vec<String> = without.into_iter().collect();
    out += &section("Packages without a licence text", &without.join("\n"));

    let dist = root().join("dist");
    std::fs::create_dir_all(&dist).map_err(|e| e.to_string())?;
    write(dist.join("terp-licences.txt"), out.as_bytes())?;
    println!("dist/terp-licences.txt");
    Ok(())
}

fn output(command: &mut Command) -> Result<String, String> {
    let out = command
        .stderr(std::process::Stdio::inherit())
        .output()
        .map_err(|e| format!("can't run {:?}: {e}", command.get_program()))?;
    if !out.status.success() {
        return Err(format!("{command:?} failed: {}", out.status));
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

/// The packages in the output of `cargo tree`, as `name version`, with their
/// licence and address. Those of this repository are left out.
fn packages(tree: &str) -> BTreeMap<String, String> {
    tree.lines()
        .filter_map(|line| line.split_once('|'))
        .filter(|(package, _)| !package.starts_with("terp-"))
        .filter_map(|(package, licence)| {
            let mut words = package.split(' ');
            let (name, version) = (words.next()?, words.next()?);
            let licence = licence.trim_end_matches(" (*)").to_owned();
            Some((
                format!("{name} {}", version.trim_start_matches('v')),
                licence,
            ))
        })
        .collect()
}

/// The licence texts in the folder of a package.
fn files(folder: &Path) -> Result<Vec<String>, String> {
    let fail = |e: std::io::Error| format!("can't read {}: {e}", folder.display());
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).map_err(fail)? {
        let path = entry.map_err(fail)?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if path.is_file() && is_licence(&name) {
            found.push(String::from_utf8_lossy(&std::fs::read(&path).map_err(fail)?).into_owned());
        }
    }
    Ok(found)
}

fn is_licence(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "license",
        "licence",
        "copying",
        "copyright",
        "notice",
        "unlicense",
    ]
    .iter()
    .any(|start| name.starts_with(start))
}

/// Each text once, with the packages that carry it.
#[derive(Default)]
struct Texts(BTreeMap<String, (String, BTreeSet<String>)>);

impl Texts {
    fn add(&mut self, package: &str, text: &str) {
        // Many copies differ only in how their lines are broken.
        let key = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if !key.is_empty() {
            let entry = self
                .0
                .entry(key)
                .or_insert_with(|| (text.to_owned(), BTreeSet::new()));
            entry.1.insert(package.to_owned());
        }
    }

    fn print(&self) -> String {
        let one = |(text, packages): &(String, BTreeSet<String>)| {
            let packages: Vec<&str> = packages.iter().map(String::as_str).collect();
            section(&packages.join(", "), text)
        };
        self.0.values().map(one).collect()
    }
}

fn section(title: &str, text: &str) -> String {
    format!(
        "{}\n{title}\n\n{}\n\n",
        "=".repeat(80),
        text.trim_matches('\n')
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_of_others_are_read_from_the_tree() {
        let tree = "terp-esp32 v0.1.0 (/a/crates/terp-esp32)|MIT\n\
                    aes v0.9.3|MIT OR Apache-2.0\n\
                    aes v0.9.3|MIT OR Apache-2.0 (*)\n\
                    lora-phy v3.0.2-alpha (https://github.com/lora-rs/lora-rs?rev=1#1)|MIT\n\n";
        let found: Vec<_> = packages(tree).into_iter().collect();
        let of = |package: &str, licence: &str| (package.to_owned(), licence.to_owned());
        assert_eq!(
            found,
            [
                of("aes 0.9.3", "MIT OR Apache-2.0"),
                of("lora-phy 3.0.2-alpha", "MIT")
            ]
        );
    }

    #[test]
    fn a_text_that_packages_share_is_printed_once() {
        let mut texts = Texts::default();
        texts.add("b 1.0.0", "Free to\nuse.\n");
        texts.add("a 1.0.0", "Free to use.");
        texts.add("c 1.0.0", "Other.");
        texts.add("d 1.0.0", "\n");
        let printed = texts.print();
        assert!(printed.contains("\na 1.0.0, b 1.0.0\n\nFree to\nuse.\n"));
        assert_eq!(printed.matches("Free to").count(), 1);
        assert!(printed.contains("\nc 1.0.0\n\nOther.\n"));
        assert!(!printed.contains("d 1.0.0"));
    }

    #[test]
    fn licence_files_are_known_by_their_name() {
        for name in [
            "LICENSE",
            "LICENSE-MIT.txt",
            "license.md",
            "COPYING",
            "UNLICENSE",
            "NOTICE",
        ] {
            assert!(is_licence(name), "{name}");
        }
        assert!(!is_licence("README.md"));
    }
}
