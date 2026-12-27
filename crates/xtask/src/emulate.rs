//! Runs a finished firmware file for an nRF52840 board in Renode, on a virtual
//! SX1262 radio, and checks what only a board could show before: that it
//! starts, uses the radio, keeps its settings and comes back from a crash.
//! `tools/emulator/` has the parts of the chip that Renode lacks.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{compare::fetch, read, root, run, write};

const FLASH: usize = 0x10_0000;
/// Where the official firmware has its files, and Terp its settings.
const SETTINGS: usize = 0xE_D000;
/// In the bootloader, where it has the text about itself.
const BOOTLOADER_TEXT: usize = 0xF_C000;
const BOOTLOADER: &str = "0.9.2-OTAFIX2.2";

/// The board's name in the file, its own name, and where its firmware starts.
const BOARDS: [(&str, &str, usize); 2] = [
    ("rak4631", "RAK4631", 0x2_6000),
    ("solar-p1", "SenseCAP Solar Node P1", 0x2_7000),
];

/// A group message on a channel without a known key, flooded without a region.
const PACKET: &str = "1500AB1234000102030405060708090A0B0C0D0E0F";

/// What the output of a scenario's commands has to show.
type Check = fn(&Output) -> Result<(), String>;

struct Scenario {
    name: &'static str,
    /// On the settings of the official firmware instead of an empty flash.
    official: bool,
    /// For Renode's monitor.
    commands: String,
    check: Check,
}

/// What a scenario printed, split at each `echo "---"`.
struct Output {
    parts: Vec<String>,
    board: &'static str,
}

impl Output {
    fn has(&self, part: usize, wanted: &str) -> Result<(), String> {
        let text = self.parts.get(part).ok_or("it stopped early")?;
        if text.contains(wanted) {
            Ok(())
        } else {
            Err(format!("no '{wanted}' in:\n{}", text.trim()))
        }
    }

    /// The answer to the only `get` command of a part.
    fn answer(&self, part: usize) -> Result<&str, String> {
        let text = self.parts.get(part).ok_or("it stopped early")?;
        text.lines()
            .find_map(|line| line.trim().strip_prefix("> "))
            .ok_or(format!("no answer in:\n{}", text.trim()))
    }
}

/// Types a line and prints the answer.
fn ask(line: &str) -> String {
    format!("usb Type \"{line}\"\nemulation RunFor \"2\"\nusb Printed\necho \"---\"\n")
}

fn wait(seconds: u32) -> String {
    format!("emulation RunFor \"{seconds}\"\n")
}

/// A crash, by jumping to where there is no code.
fn crash() -> String {
    format!("cpu PC 0xE0000000\n{}", wait(5))
}

fn scenarios() -> Vec<Scenario> {
    vec![
        Scenario {
            name: "starts and passes its self-test",
            official: false,
            commands: wait(5) + &ask("selftest") + &ask("get bootloader.ver"),
            check: |out| {
                for wanted in ["radio: OK", "storage: OK", "battery: OK", "queues: OK"] {
                    out.has(0, wanted)?;
                }
                out.has(0, &format!(" on {}", out.board))?;
                out.has(1, &format!("> {BOOTLOADER}"))
            },
        },
        Scenario {
            name: "passes a packet on, once",
            official: false,
            commands: wait(5)
                + &ask("region allowf *")
                + &ask("trace on")
                + &format!("spi.radio Hear \"{PACKET}\"\n{}", wait(5))
                + "usb Printed\nspi.radio Sent\necho \"---\"\n"
                + &format!("spi.radio Hear \"{PACKET}\"\n{}", wait(5))
                + "usb Printed\nspi.radio Sent\necho \"---\"\n",
            check: |out| {
                out.has(2, "forward in ")?;
                // One hop, its own address, and the same contents.
                out.has(2, "\n1501")?;
                out.has(2, &PACKET[4..])?;
                out.has(3, "drop: duplicate")?;
                match out.has(3, &PACKET[4..]) {
                    Ok(()) => Err("it sent the copy too".into()),
                    Err(_) => Ok(()),
                }
            },
        },
        Scenario {
            name: "keeps its key and settings over a restart",
            official: false,
            commands: wait(5)
                + &ask("set name Emulated")
                + &ask("get public.key")
                + &ask("reboot")
                + &wait(5)
                + &ask("get public.key")
                + &ask("get name")
                + "nvmc BadWrites\necho \"---\"\n",
            check: |out| {
                if out.answer(1)? != out.answer(3)? {
                    return Err("another key after the restart".into());
                }
                out.has(4, "> Emulated")?;
                out.has(5, "0x00000000")
            },
        },
        Scenario {
            name: "takes over the settings of the official firmware",
            official: true,
            commands: wait(5) + &ask("get name") + &ask("region"),
            check: |out| {
                out.has(0, "> Dak")?;
                out.has(1, "nl-19")
            },
        },
        Scenario {
            name: "keeps its settings when the power is cut while saving",
            official: false,
            commands: wait(5)
                + &ask("get public.key")
                + &ask("set name Cut0")
                + &(1..=6)
                    .map(|change| {
                        format!("nvmc CutAfter {change}\nusb Type \"set name Cut{change}\"\n")
                            + &wait(6)
                            + "nvmc CutAfter 0\nusb Printed\n"
                            + &ask("get name")
                            + &ask("get public.key")
                    })
                    .collect::<String>()
                + "nvmc Cuts\necho \"---\"\n",
            check: |out| {
                let mut name = "Cut0".to_owned();
                for change in 1..=6 {
                    let found = out.answer(change * 2)?;
                    let new = format!("Cut{change}");
                    if found != name && found != new {
                        return Err(format!("'{found}' after a cut at change {change}"));
                    }
                    name = found.to_owned();
                    if out.answer(change * 2 + 1)? != out.answer(0)? {
                        return Err(format!("another key after a cut at change {change}"));
                    }
                }
                // Saving takes fewer changes than the last ones wait for.
                match out.has(14, "0x00000000") {
                    Ok(()) => Err("the power was never cut".into()),
                    Err(_) => Ok(()),
                }
            },
        },
        Scenario {
            name: "goes to Bluetooth update mode when new firmware keeps crashing",
            official: false,
            commands: wait(3)
                + "power Retained\necho \"---\"\n"
                + &crash().repeat(4)
                + "power Retained\ncpu IsHalted\necho \"---\"\n",
            check: |out| {
                out.has(0, "0x00000000")?;
                out.has(1, "0x000000A8")?;
                out.has(1, "True")
            },
        },
        Scenario {
            name: "goes to Bluetooth update mode when new firmware hangs",
            official: false,
            commands: wait(20)
                + "cpu IsHalted true\nspi.radio Ticking false\n"
                + &wait(550)
                + "power WatchdogResets\necho \"---\"\n"
                + &wait(70)
                + "power WatchdogResets\npower Retained\necho \"---\"\n",
            check: |out| {
                out.has(0, "0x00000000")?;
                out.has(1, "0x00000001")?;
                out.has(1, "0x000000A8")
            },
        },
        Scenario {
            name: "only restarts after a crash once it has worked",
            official: false,
            commands: wait(5)
                + &ask("reboot")
                + &wait(5)
                + &crash().repeat(5)
                + "power Retained\necho \"---\"\n"
                + &ask("ver"),
            check: |out| {
                out.has(1, "0x00000000")?;
                out.has(2, "Terp ")
            },
        },
    ]
}

/// The flash of a board with this firmware on it.
fn flash(uf2: &[u8], start: usize, official: bool) -> Result<Vec<u8>, String> {
    let mut flash = vec![0xff; FLASH];
    let text = format!("UF2 Bootloader {BOOTLOADER} lib/nrfx\r\n");
    flash[BOOTLOADER_TEXT..][..text.len()].copy_from_slice(text.as_bytes());
    for block in uf2.chunks(512) {
        let number = |at: usize| {
            block
                .get(at..at + 4)
                .map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()) as usize)
        };
        let (Some(at), Some(len)) = (number(12), number(16)) else {
            return Err("the file is cut off".into());
        };
        let (Some(from), Some(to)) = (
            block.get(32..32 + len),
            flash.get_mut(at..at.saturating_add(len)),
        ) else {
            return Err("this is not a .uf2 file for the board".into());
        };
        to.copy_from_slice(from);
    }
    if flash[start..start + 4] == [0xff; 4] {
        return Err(format!("nothing starts at {start:#x}"));
    }
    if official {
        let files = read_path(&root().join("crates/terp-repeater/tests/official-nrf.img"))?;
        flash[SETTINGS..][..files.len()].copy_from_slice(&files);
    }
    Ok(flash)
}

/// FICR and UICR: what the factory and the first firmware wrote.
fn information() -> Vec<u8> {
    let mut data = vec![0xff; 0x2000];
    for (at, value) in [
        (0x010, 0x1000u32), // Page size
        (0x014, 0x100),     // Pages
        (0x060, 0x1122_3344),
        (0x064, 0x5566_7788),
        (0x100, 0x5_2840),
        (0x130, 8),
        (0x134, 3),
        (0x1200, 18), // The reset pin, twice
        (0x1204, 18),
        (0x120C, 0xffff_fffe), // No NFC
    ] {
        data[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    data
}

fn read_path(path: &Path) -> Result<Vec<u8>, String> {
    read(path.to_str().ok_or("the path is not UTF-8")?)
}

/// The virtual radio, built from its source the first time.
fn radio(work: &Path) -> Result<PathBuf, String> {
    fetch(
        work,
        "virtual-sx1262",
        "https://github.com/MeshBench/virtual-sx1262.git",
        "4a4e004827385904a08823dd9112c9c844060ae2",
    )?;
    let source = work.join("virtual-sx1262");
    let library = source.join(format!(
        "build/{}virtualsx1262{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ));
    if !library.exists() {
        run(Command::new("./build.sh")
            .arg("shared")
            .current_dir(&source))?;
    }
    Ok(library)
}

/// Runs one scenario in its own Renode.
fn play(
    scenario: &Scenario,
    (board, model, start): (&str, &'static str, usize),
    uf2: &[u8],
    dir: &Path,
    radio: &Path,
) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    write(
        dir.join("flash.bin"),
        &flash(uf2, start, scenario.official)?,
    )?;
    write(dir.join("information.bin"), &information())?;
    let tools = root().join("tools/emulator");
    let tools = tools.canonicalize().map_err(|e| e.to_string())?;
    let (tools, here) = (tools.display(), dir.display());
    let script = format!(
        r#"include @{tools}/nrf52840.cs
include @{tools}/pins.cs
include @{tools}/usb.cs
include @{tools}/sx1262.cs
mach create "{board}"
machine LoadPlatformDescription @{tools}/{board}.repl
sysbus LoadBinary @{here}/flash.bin 0x0
sysbus LoadBinary @{here}/information.bin 0x10000000
macro reset
"""
    cpu VectorTableOffset {start:#x}
    cpu SP `sysbus ReadDoubleWord {start:#x}`
    cpu PC `sysbus ReadDoubleWord {:#x}`
"""
runMacro $reset
logLevel 3
emulation SetGlobalAdvanceImmediately true
emulation SetGlobalQuantum "0.001"
echo "==="
{}quit
"#,
        start + 4,
        scenario.commands
    );
    write(dir.join("run.resc"), script.as_bytes())?;
    let renode = std::env::var("RENODE").unwrap_or("renode".into());
    let out = Command::new(&renode)
        .args(["--disable-xwt", "--console", "--plain"])
        .arg(dir.join("run.resc"))
        .env("VIRTUAL_SX1262", radio)
        .output()
        .map_err(|e| format!("can't run {renode}, set RENODE to its path: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    write(dir.join("output.txt"), text.as_bytes())?;
    let played = text
        .split_once("\n===")
        .ok_or("Renode didn't start the board")?
        .1;
    if let Some(line) = played.lines().find(|line| line.contains("[ERROR]")) {
        return Err(line.to_owned());
    }
    (scenario.check)(&Output {
        parts: played.split("---").map(str::to_owned).collect(),
        board: model,
    })
}

/// Runs the `.uf2` files, each in every scenario.
pub fn files(files: &[&str]) -> Result<(), String> {
    let work = root().join("target/emulate");
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let work = work.canonicalize().map_err(|e| e.to_string())?;
    let radio = radio(&work)?;
    let mut failed = 0;
    for file in files {
        let name = Path::new(file)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let board = *BOARDS
            .iter()
            .find(|board| name.starts_with(&format!("terp-{}-", board.0)))
            .ok_or(format!("{file} is not a .uf2 for the RAK4631 or Solar P1"))?;
        let uf2 = read(file)?;
        println!("{name}, emulated:");
        let scenarios = scenarios();
        // As many at once as a small computer can take.
        for group in scenarios.chunks(4) {
            let results: Vec<_> = std::thread::scope(|scope| {
                let runs: Vec<_> = group
                    .iter()
                    .map(|scenario| {
                        let dir = work
                            .join(board.0)
                            .join(scenario.name.replace([' ', ','], "-"));
                        let (uf2, radio) = (&uf2, &radio);
                        scope.spawn(move || play(scenario, board, uf2, &dir, radio))
                    })
                    .collect();
                runs.into_iter()
                    .map(|run| run.join().unwrap_or(Err("the check crashed".into())))
                    .collect()
            });
            for (scenario, result) in group.iter().zip(results) {
                match result {
                    Ok(()) => println!("  ok      {}", scenario.name),
                    Err(e) => {
                        failed += 1;
                        println!("  FAILED  {}: {e}", scenario.name);
                    }
                }
            }
        }
    }
    if failed == 0 {
        Ok(())
    } else {
        Err(format!(
            "{failed} failed; the output is in {}",
            work.display()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::images;

    #[test]
    fn a_file_lands_where_the_board_starts_it() {
        let uf2 = images::uf2(&[7; 1000], 0x2_6000).unwrap();
        let empty = flash(&uf2, 0x2_6000, false).unwrap();
        assert_eq!(empty[0x2_6000..][..1000], [7; 1000]);
        assert_eq!(empty[SETTINGS], 0xff);
        assert_ne!(
            flash(&uf2, 0x2_6000, true).unwrap()[SETTINGS..],
            empty[SETTINGS..]
        );
        assert!(flash(&uf2, 0x2_7000, false).is_err(), "for another board");
        assert!(flash(&uf2[..700], 0x2_6000, false).is_err(), "cut off");
    }
}
