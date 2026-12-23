//! `cargo xtask app`: the desktop app as one file to give to somebody, for the
//! system it is built on.

use std::path::Path;
use std::process::Command;

use crate::{root, run, version, write};

const NAME: &str = "terp-desktop";

/// macOS stops a program that uses Bluetooth without saying why, and gives
/// one without an identifier no way to be allowed.
fn info_plist(version: &str) -> String {
    let entries = [
        ("CFBundleName", "Terp"),
        ("CFBundleDisplayName", "Terp"),
        ("CFBundleIdentifier", "io.github.borrowcheckmate.terp"),
        ("CFBundleExecutable", NAME),
        ("CFBundlePackageType", "APPL"),
        ("CFBundleShortVersionString", version),
        ("LSMinimumSystemVersion", "11.0"),
        (
            "NSBluetoothAlwaysUsageDescription",
            "Terp uses Bluetooth to update repeaters nearby.",
        ),
    ];
    let entries: String = entries
        .iter()
        .map(|(key, value)| format!("  <key>{key}</key><string>{value}</string>\n"))
        .collect();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n{entries}  <key>NSHighResolutionCapable</key><true/>\n</dict>\n</plist>\n"
    )
}

/// Builds the app and packs it with the licence into `dist/`.
pub fn package() -> Result<(), String> {
    let source = root().join("crates/terp-desktop");
    run(Command::new("cargo")
        .args(["build", "--release", "--locked"])
        .current_dir(&source))?;
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map_or_else(|| source.join("target"), |dir| root().join(dir));
    let program = format!("{NAME}{}", std::env::consts::EXE_SUFFIX);
    let built = target.join("release").join(&program);

    let version = version();
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let name = format!("{NAME}-{version}-{os}-{arch}");
    // A folder of this task's own, made anew.
    let staging = target.join("package").join(&name);
    let fail = |e: std::io::Error| format!("can't prepare {}: {e}", staging.display());
    if staging.exists() {
        std::fs::remove_dir_all(&staging).map_err(fail)?;
    }
    let programs = match os {
        "macos" => staging.join("Terp.app/Contents/MacOS"),
        _ => staging.clone(),
    };
    std::fs::create_dir_all(&programs).map_err(fail)?;
    std::fs::copy(&built, programs.join(&program)).map_err(fail)?;
    std::fs::copy(root().join("LICENSE"), staging.join("LICENSE.txt")).map_err(fail)?;

    let dist = root().join("dist");
    std::fs::create_dir_all(&dist).map_err(|e| e.to_string())?;
    let packed = dist.join(format!("{name}{}", ending(os)));
    if os == "macos" {
        let app = staging.join("Terp.app");
        write(
            app.join("Contents/Info.plist"),
            info_plist(&version).as_bytes(),
        )?;
        // Signed by nobody, which an Apple chip needs to start it at all.
        run(Command::new("codesign")
            .args(["--force", "--sign", "-"])
            .arg(&app))?;
        run(Command::new("ditto")
            .args(["-c", "-k"])
            .arg(&staging)
            .arg(&packed))?;
    } else {
        pack(&staging, &packed)?;
    }
    println!("{}", packed.display());
    Ok(())
}

fn ending(os: &str) -> &'static str {
    match os {
        "macos" | "windows" => ".zip",
        _ => ".tar.gz",
    }
}

fn pack(folder: &Path, to: &Path) -> Result<(), String> {
    let (parent, name) = folder
        .parent()
        .zip(folder.file_name())
        .ok_or("no folder to pack")?;
    // The one of Windows itself writes zip files; Git brings one that doesn't.
    let tar = match std::env::var_os("SystemRoot") {
        Some(windows) => Path::new(&windows).join("System32").join("tar.exe"),
        None => "tar".into(),
    };
    // `-a` picks the format by the ending.
    run(Command::new(tar)
        .arg("-caf")
        .arg(to)
        .arg("-C")
        .arg(parent)
        .arg(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_is_told_why_bluetooth_is_used() {
        let plist = info_plist("v1.2.3");
        assert!(plist.contains("<key>NSBluetoothAlwaysUsageDescription</key><string>Terp uses"));
        assert!(plist.contains("<string>v1.2.3</string>"));
        assert_eq!(
            plist.matches("<key>").count(),
            plist.matches("</key>").count()
        );
    }
}
