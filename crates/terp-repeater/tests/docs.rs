//! Keeps the documentation in step with the firmware.

use std::{fs, path::Path};

fn read(path: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    fs::read_to_string(root.join(path)).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// Every setting can be reset with `unset`, so its match arms name them all.
#[test]
fn every_setting_is_documented() {
    let source = read("crates/terp-repeater/src/app/config.rs");
    let unset = source.split_once("pub fn unset(").unwrap().1;
    let arms = unset.split_once("match setting {").unwrap().1;
    let arms = arms.split_once("_ => return Err").unwrap().0;
    let settings: Vec<_> = arms
        .lines()
        .filter_map(|line| line.split_once("=>").map(|(names, _)| names))
        .flat_map(|names| names.split('"').skip(1).step_by(2))
        .collect();
    assert!(settings.len() > 30, "found only {settings:?}");

    let docs = read("CONFIG.md");
    let missing: Vec<_> = settings
        .into_iter()
        // Some have their own commands: `region default`, `filter age`, `gps on`,
        // `mailbox add`.
        .filter(|name| {
            let command = match (name.strip_prefix("region."), name.strip_prefix("filter.")) {
                (Some(name), _) => format!("region {name} "),
                (_, Some(name)) => format!("filter {name} "),
                _ if *name == "gps" => String::from("`gps on`"),
                _ if *name == "mailbox" => String::from("mailbox add "),
                _ => format!("set {name} "),
            };
            !docs.contains(&command)
        })
        .collect();
    assert!(missing.is_empty(), "not in CONFIG.md: {missing:?}");
}

#[test]
fn links_between_pages_work() {
    let pages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/src");
    for page in fs::read_dir(&pages).unwrap() {
        let page = page.unwrap().path();
        if page.extension().is_none_or(|extension| extension != "md") {
            continue;
        }
        let text = fs::read_to_string(&page).unwrap();
        for link in text.split("](").skip(1) {
            let target = link.split([')', '#']).next().unwrap();
            assert!(
                target.starts_with("https://") || pages.join(target).is_file(),
                "{}: {target}",
                page.display()
            );
        }
    }
}
