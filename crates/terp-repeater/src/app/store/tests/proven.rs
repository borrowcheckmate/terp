//! The page with the proven build, which the nRF boards have besides the
//! settings.
use super::*;
use crate::failed_starts::{is_proven, prove};

/// A page that neither the old files nor the spare slot use.
const MARK: u32 = ((PAGES + 2) * PAGE) as u32;

fn with_mark_page() -> Flash {
    Flash::new((PAGES + 3) * PAGE)
}

#[test]
fn the_proven_build_and_the_settings_leave_each_other_alone() {
    let flash = with_mark_page();
    flash.fill(0, NRF_IMAGE);
    let expected = read(&mut Kind::Nrf.store(&flash)).unwrap();

    // Even a mark from before the first start doesn't stop the takeover.
    prove(&mut flash.clone(), MARK, "0.1.0+first").unwrap();
    takes_over(Kind::Nrf, &flash, &expected);

    let mut store = Kind::Nrf.open(&flash);
    for seed in 0..5 {
        save(&mut store, &settings(seed, 100)).unwrap();
        store.append_post(b"post").unwrap();
    }
    store.forget_posts().unwrap();
    assert!(is_proven(&mut flash.clone(), MARK, "0.1.0+first"));
    assert_eq!(read(&mut store).unwrap(), settings(4, 100));
}

#[test]
fn only_the_build_that_was_proven_is_proven() {
    let mut flash = with_mark_page();
    assert!(!is_proven(&mut flash, MARK, "0.1.0+abc"));
    prove(&mut flash, MARK, "0.1.0+abc.dirty").unwrap();
    assert!(!is_proven(&mut flash, MARK, "0.1.0+abc"));
    prove(&mut flash, MARK, "0.1.0+abc").unwrap();
    assert!(is_proven(&mut flash, MARK, "0.1.0+abc"));
    assert!(!is_proven(&mut flash, MARK, "0.1.0+abc.dirty"));

    // Proving it again changes nothing, so this works without power.
    flash.every_power_cut(|mut flash| {
        prove(&mut flash, MARK, "0.1.0+abc").unwrap();
        true
    });
}

#[test]
fn a_power_cut_while_proving_can_be_repeated() {
    let before = with_mark_page();
    prove(&mut before.clone(), MARK, "0.1.0+old").unwrap();
    before.every_power_cut(|mut flash| {
        let done = prove(&mut flash, MARK, "0.1.0+new").is_ok();
        flash.restore_power();
        prove(&mut flash, MARK, "0.1.0+new").unwrap();
        assert!(is_proven(&mut flash, MARK, "0.1.0+new"));
        done
    });
}
