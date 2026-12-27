//! The simulated mesh against another commit, and against the official
//! MeshCore repeater, which is downloaded and built unchanged.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{root, run};

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(from).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn print_file(path: &Path) -> Result<(), String> {
    print!(
        "{}",
        std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?
    );
    Ok(())
}

/// Removes the worktree when done, also after a failure.
struct Worktree(PathBuf);

impl Drop for Worktree {
    fn drop(&mut self) {
        let _ = Command::new("git")
            .args(["worktree", "remove", "--force"])
            .arg(&self.0)
            .current_dir(root())
            .status();
    }
}

/// The mesh on `commit` against the working tree, both with the simulator of
/// the working tree, as a Markdown table on stdout.
pub fn mesh(commit: &str) -> Result<(), String> {
    let root = root();
    let results = root.join("target/compare-mesh");
    let _ = std::fs::remove_dir_all(&results);
    std::fs::create_dir_all(&results).map_err(|e| e.to_string())?;
    let base = results.join("base");
    run(Command::new("git")
        .args(["worktree", "add", "--quiet", "--detach"])
        .arg(&base)
        .arg(commit)
        .current_dir(&root))?;
    let _worktree = Worktree(base.clone());
    let mesh = "crates/terp-repeater/tests/mesh";
    std::fs::remove_dir_all(base.join(mesh)).map_err(|e| format!("{commit} has no {mesh}: {e}"))?;
    copy_dir(&root.join(mesh), &base.join(mesh))?;
    std::fs::copy(
        root.join("tools/mesh-viewer.html"),
        base.join("tools/mesh-viewer.html"),
    )
    .map_err(|e| e.to_string())?;
    // Cargo can't tell the two checkouts apart, so in one target directory it
    // would run the first version twice.
    let compare = |dir: &Path, target: PathBuf, vars: &[(&str, PathBuf)]| {
        let mut command = Command::new("cargo");
        command.args([
            "test",
            "--quiet",
            "--locked",
            "-p",
            "terp-repeater",
            "--test",
            "mesh",
            "--",
            "--ignored",
            "compare",
        ]);
        command
            .current_dir(dir)
            .env("CARGO_TARGET_DIR", target)
            .stdout(std::io::stderr());
        vars.iter().for_each(|(k, v)| {
            command.env(k, v);
        });
        run(&mut command)
    };
    compare(
        &base,
        root.join("target/mesh-base"),
        &[("MESH_AFTER", results.join("before"))],
    )?;
    compare(
        &root,
        root.join("target"),
        &[
            ("MESH_BEFORE", results.join("before")),
            ("MESH_AFTER", results.join("table")),
        ],
    )?;
    print_file(&results.join("table"))
}

/// A repository at a commit in `work/dir`, fetched only when it isn't there.
pub fn fetch(work: &Path, dir: &str, url: &str, commit: &str) -> Result<(), String> {
    let path = work.join(dir);
    let head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&path)
        .output();
    if matches!(&head, Ok(out) if out.status.success() && out.stdout.trim_ascii() == commit.as_bytes())
    {
        return Ok(());
    }
    let _ = std::fs::remove_dir_all(&path);
    run(Command::new("git").args(["init", "--quiet"]).arg(&path))?;
    run(Command::new("git")
        .args(["fetch", "--quiet", "--depth", "1", url, commit])
        .current_dir(&path))?;
    run(Command::new("git")
        .args(["checkout", "--quiet", "FETCH_HEAD"])
        .current_dir(&path))
}

/// The files in `dir` ending in `.ext`.
fn sources(dir: &Path, ext: &str) -> Result<Vec<PathBuf>, String> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == ext))
        .collect();
    found.sort();
    Ok(found)
}

/// Compiles `files` into objects in `out`.
fn compile(compiler: &str, out: &Path, flags: &[String], files: &[PathBuf]) -> Result<(), String> {
    run(Command::new(compiler)
        .arg("-c")
        .args(flags)
        .args(files)
        .current_dir(out))
}

/// Builds the official repeater and room server, both v1.19.0, as a library for
/// the simulator.
fn build_official(work: &Path, shim: &Path) -> Result<(), String> {
    fetch(
        work,
        "meshcore",
        "https://github.com/meshcore-dev/MeshCore.git",
        "a2921870ce519bc05db29e1a8aa6d717ba19624c",
    )?;
    fetch(
        work,
        "arduinolibs",
        "https://github.com/rweather/arduinolibs.git",
        "37a76b8f7516568e1c575b6dc9268da1ccaac6b6",
    )?;
    // The filesystem it uses on ESP32 boards, from the ESP-IDF 4.4.7 it is built with.
    fetch(
        work,
        "spiffs",
        "https://github.com/pellepl/spiffs.git",
        "0dbb3f71c5f6fae3747a9d935372773762baf852",
    )?;
    // The filesystem it uses on nRF boards, from the version it is built with.
    let nrf = "https://raw.githubusercontent.com/meshcore-dev/Adafruit_nRF52_Arduino/d541301665b40959682252911e57b11df3ee651a";
    let lfs = work.join("littlefs1");
    std::fs::create_dir_all(&lfs).map_err(|e| e.to_string())?;
    for file in ["lfs.c", "lfs.h", "lfs_util.c", "lfs_util.h"] {
        run(Command::new("curl")
            .args([
                "-fsSL",
                &format!("{nrf}/libraries/Adafruit_LittleFS/src/littlefs/{file}"),
                "-o",
            ])
            .arg(lfs.join(file)))?;
    }
    let include = work.join("include");
    let write = |path: PathBuf, text: String| {
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    };
    for header in [
        "Arduino",
        "Stream",
        "FS",
        "LittleFS",
        "RTClib",
        "CayenneLPP",
    ] {
        write(
            include.join(format!("{header}.h")),
            format!("#include \"{}/arduino.h\"\n", shim.display()),
        )?;
    }
    // Its configuration includes these two headers of its own tests.
    write(
        include.join("params_test.h"),
        "#include <stdint.h>\ntypedef int32_t s32_t;\ntypedef uint32_t u32_t;\ntypedef int16_t s16_t;\ntypedef uint16_t u16_t;\ntypedef int8_t s8_t;\ntypedef uint8_t u8_t;\n".into(),
    )?;
    write(include.join("testrunner.h"), String::new())?;
    let (core, crypto, spiffs) = (
        work.join("meshcore/src"),
        work.join("arduinolibs/libraries/Crypto"),
        work.join("spiffs/src"),
    );
    let dirs = ["objects", "ed25519", "spiffs-objects", "room-objects"].map(|d| work.join(d));
    for dir in &dirs {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let i = |p: &Path| format!("-I{}", p.display());
    let flags = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    // As ESP-IDF configures it, where that differs from its own defaults. It
    // writes some unset bytes of its stack, which would differ between images.
    let mut spiffs_flags = flags(&["-O2", "-w", "-fPIC", "-ftrivial-auto-var-init=zero"]);
    spiffs_flags.extend([i(&include), i(&spiffs), i(&spiffs.join("default"))]);
    spiffs_flags.extend(flags(&[
        "-DSPIFFS_OBJ_META_LEN=4",
        "-DSPIFFS_USE_MAGIC=1",
        "-DSPIFFS_USE_MAGIC_LENGTH=1",
        "-DSPIFFS_HAL_CALLBACK_EXTRA=1",
    ]));
    let mut files = sources(&spiffs, "c")?;
    files.push(shim.join("spiffs.c"));
    compile("cc", &dirs[2], &spiffs_flags, &files)?;
    // Apart, as it has a sha512 and the other library a SHA512.
    compile(
        "cc",
        &dirs[1],
        &flags(&["-O2", "-w", "-fPIC"]),
        &sources(&work.join("meshcore/lib/ed25519"), "c")?,
    )?;
    let mut lfs_flags = flags(&[
        "-O2",
        "-w",
        "-fPIC",
        "-DLFS_NO_ASSERT=1",
        "-DLFS_NO_WARN",
        "-DLFS_NO_ERROR",
    ]);
    lfs_flags.push(i(&lfs));
    let mut files = sources(&lfs, "c")?;
    files.push(shim.join("littlefs1.c"));
    compile("cc", &dirs[0], &lfs_flags, &files)?;
    let mut cpp = flags(&["-O2", "-w", "-fPIC", "-std=c++17"]);
    cpp.extend([i(&include), i(&crypto)]);
    let files: Vec<PathBuf> = [
        "AES128",
        "AESCommon",
        "BigNumberUtil",
        "BlockCipher",
        "Crypto",
        "Curve25519",
        "Ed25519",
        "Hash",
        "SHA256",
        "SHA512",
    ]
    .iter()
    .map(|f| crypto.join(format!("{f}.cpp")))
    .collect();
    compile("c++", &dirs[0], &cpp, &files)?;
    // Our radio settings, which both need to share a mesh. The rest is its own
    // default build. The platform only decides which files and chip features it looks for.
    let example = work.join("meshcore/examples/simple_repeater");
    let mut repeater = flags(&[
        "-O2",
        "-w",
        "-fPIC",
        "-std=c++17",
        "-DRP2040_PLATFORM",
        "-DMAX_NEIGHBOURS=50",
    ]);
    repeater.extend(flags(&[
        "-DLORA_FREQ=869.618",
        "-DLORA_BW=62.5",
        "-DLORA_SF=7",
        "-DLORA_CR=5",
    ]));
    repeater.extend([
        i(&include),
        i(shim),
        i(&core),
        i(&work.join("meshcore/lib/ed25519")),
        i(&crypto),
    ]);
    // Only its own code differs. Its class has the same name as the repeater's.
    let room = work.join("meshcore/examples/simple_room_server");
    let mut room_flags = repeater.clone();
    room_flags.push(i(&room));
    room_flags.extend(flags(&[
        "-DOFFICIAL_ROOM",
        "-DMyMesh=RoomMesh",
        "-DROOM_PASSWORD=\"hello\"",
    ]));
    let files = [room.join("MyMesh.cpp"), shim.join("shim.cpp")];
    compile("c++", &dirs[3], &room_flags, &files)?;
    repeater.push(i(&example));
    let mut files: Vec<PathBuf> = ["Dispatcher", "Identity", "Mesh", "Packet", "Utils"]
        .iter()
        .map(|f| core.join(format!("{f}.cpp")))
        .collect();
    let helpers = [
        "AdvertDataHelpers",
        "ClientACL",
        "CommonCLI",
        "CommonGpsPrefs",
        "CommonRadioPrefs",
        "ConfigSerializer",
        "DynamicConfigSerializer",
        "IdentityStore",
        "RegionMap",
        "StaticPoolPacketManager",
        "TransportKeyStore",
        "TxtDataHelpers",
    ];
    files.extend(
        helpers
            .iter()
            .map(|f| core.join(format!("helpers/{f}.cpp"))),
    );
    files.extend([example.join("MyMesh.cpp"), shim.join("shim.cpp")]);
    compile("c++", &dirs[0], &repeater, &files)?;
    let library = work.join("libofficial.a");
    let _ = std::fs::remove_file(&library);
    let mut objects = Vec::new();
    for dir in &dirs {
        objects.extend(sources(dir, "o")?);
    }
    run(Command::new("ar").arg("rcs").arg(&library).args(objects))
}

/// Against the official firmware. `play` only writes `target/mesh.html`,
/// `load` measures spam and throughput, `capacity` the highest rate at which
/// 90% and 75% of the messages still arrive, `delivery` messages with a route and
/// a dense mesh, `chart` the README's chart.
pub fn official(mode: Option<&str>) -> Result<(), String> {
    let root = root();
    let shim = root
        .join("crates/terp-repeater/tests/mesh/official")
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let work = root.join("target/official-source");
    std::fs::create_dir_all(work.join("include")).map_err(|e| e.to_string())?;
    let work = work.canonicalize().map_err(|e| e.to_string())?;
    build_official(&work, &shim)?;
    let runtime = if cfg!(target_os = "macos") {
        "c++"
    } else {
        "stdc++"
    };
    let flags = format!(
        "--cfg official -L {} -l static=official -l {runtime}",
        work.display()
    );
    let target = root.join("target/official");
    let test = |args: &[&str], vars: &[(&str, PathBuf)]| {
        // Cargo doesn't notice a new library.
        if let Ok(deps) = std::fs::read_dir(target.join("release/deps")) {
            for entry in deps
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with("mesh-"))
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let mut command = Command::new("cargo");
        command
            .args([
                "test",
                "--quiet",
                "--release",
                "--locked",
                "-p",
                "terp-repeater",
                "--test",
                "mesh",
                "--",
            ])
            .args(args);
        command
            .current_dir(&root)
            .env("RUSTFLAGS", &flags)
            .env("CARGO_TARGET_DIR", &target)
            .stdout(std::io::stderr());
        vars.iter().for_each(|(k, v)| {
            command.env(k, v);
        });
        run(&mut command)
    };
    match mode {
        Some("play") => test(&["--ignored", "write_viewer"], &[]),
        Some("load") => {
            test(
                &["--ignored", "load::table::table"],
                &[("MESH_AFTER", work.join("load"))],
            )?;
            print_file(&work.join("load"))
        }
        Some("capacity") => {
            test(
                &["--ignored", "load::capacity::"],
                &[("MESH_AFTER", work.join("capacity"))],
            )?;
            print_file(&work.join("capacity"))
        }
        Some("delivery") => test(
            // In threads the simulations wait for each other.
            &[
                "--ignored",
                "--nocapture",
                "--test-threads=1",
                "load::delivery::",
            ],
            &[],
        ),
        Some("chart") => test(
            &["--ignored", "load::table::write_chart"],
            &[("MESH_AFTER", root.join("docs/src"))],
        ),
        Some(other) => Err(format!("unknown mode {other}")),
        None => {
            test(&["official::", "remote::", "room::"], &[])?;
            test(
                &["--ignored", "official_table"],
                &[("MESH_AFTER", work.join("defaults"))],
            )?;
            test(
                &["--ignored", "official_table"],
                &[
                    ("MESH_AFTER", work.join("settings")),
                    ("TERP_PROFILE", shim.join("settings.conf")),
                ],
            )?;
            println!("| Mesh | Firmware | Delivered | Time to cross | Collisions | Airtime |");
            println!("| --- | --- | --- | --- | --- | --- |");
            let mut rows: Vec<String> = Vec::new();
            for file in ["defaults", "settings"] {
                let text = std::fs::read_to_string(work.join(file)).map_err(|e| e.to_string())?;
                rows.extend(text.lines().map(str::to_owned));
            }
            rows.sort();
            rows.iter().for_each(|r| println!("{r}"));
            Ok(())
        }
    }
}
