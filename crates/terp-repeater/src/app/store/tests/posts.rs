//! The room's posts next to the settings.
use super::*;
use crate::app::room::MAX_POSTS;

fn post(number: usize) -> Vec<u8> {
    settings(number, 40 + number * 7 % 148)
}

fn numbers(store: &mut SettingsStore<Flash>, last: usize) -> Vec<usize> {
    let found = store.posts().unwrap();
    found
        .iter()
        .map(|found| (0..=last).rfind(|n| post(*n) == *found).unwrap())
        .collect()
}

fn with_posts(kind: Kind, flash: &Flash) -> SettingsStore<Flash> {
    let mut store = kind.store(flash);
    if kind != Kind::Nrf {
        store = store.with_post_pages(6);
    }
    store.open().unwrap();
    store
}

#[test]
fn the_last_posts_are_kept_next_to_the_settings() {
    for kind in [Kind::Nrf, Kind::Esp, Kind::Dump] {
        let flash = kind.blank();
        let mut store = with_posts(kind, &flash);
        assert_eq!(store.posts().unwrap(), Vec::<Vec<u8>>::new());
        for number in 0..300 {
            store.append_post(&post(number)).unwrap();
            save(&mut store, &settings(number, 3000)).unwrap();
            let found = numbers(&mut with_posts(kind, &flash), number);
            // Every one, up to as many as the room shows.
            let first = (number + 1).saturating_sub(MAX_POSTS);
            assert_eq!(found, (first..=number).collect::<Vec<_>>(), "{kind:?}");
        }
        assert_eq!(read(&mut store).unwrap(), settings(299, 3000));
        store.forget_posts().unwrap();
        assert_eq!(store.posts().unwrap(), Vec::<Vec<u8>>::new());
        assert_eq!(read(&mut store).unwrap(), settings(299, 3000));
        store.append_post(&post(1)).unwrap();
        assert_eq!(numbers(&mut store, 1), [1]);
    }
}

#[test]
fn a_power_cut_loses_at_most_the_new_post_and_the_oldest() {
    let flash = Kind::Nrf.blank();
    let mut store = Kind::Nrf.open(&flash);
    save(&mut store, b"node.name=Zolder").unwrap();
    for number in 0..100 {
        flash.every_power_cut(|cut| {
            let done = Kind::Nrf.open(&cut).append_post(&post(number)).is_ok();
            cut.restore_power();
            let mut store = Kind::Nrf.open(&cut);
            let mut found = numbers(&mut store, number);
            if found.last() == Some(&number) {
                found.pop();
            } else {
                assert!(!done, "{number}");
            }
            // Two of the three pages are always whole, about 60 posts.
            let first = number.saturating_sub(MAX_POSTS - 1);
            let kept: Vec<_> = (first..number).collect();
            assert!(found.ends_with(&kept), "{number}: {found:?}");
            assert_eq!(read(&mut store).unwrap(), b"node.name=Zolder");
            // What the cut left behind doesn't get in the way.
            store.append_post(&post(number + 1)).unwrap();
            assert_eq!(numbers(&mut store, number + 1).last(), Some(&(number + 1)));
            done
        });
        store.append_post(&post(number)).unwrap();
    }
}

#[test]
fn posts_need_two_free_pages_and_an_open_store() {
    let flash = Flash::new(9 * PAGE);
    let mut store = SettingsStore::nrf(flash.clone(), SPARE, 0, 5);
    store.open().unwrap();
    assert_eq!(store.append_post(&post(0)), Err(Error::NotAvailable));
    let mut closed = Kind::Nrf.store(&flash);
    assert_eq!(closed.append_post(&post(0)), Err(Error::NotAvailable));
    assert!(flash.is_erased(4 * PAGE, 3 * PAGE));
}

#[test]
fn a_flash_that_does_not_write_a_post_is_an_error() {
    let flash = Kind::Nrf.blank();
    let mut store = Kind::Nrf.open(&flash);
    store.append_post(&post(0)).unwrap();
    flash.stop_writing(true);
    assert_eq!(store.append_post(&post(1)), Err(Error::Corrupt));
    flash.stop_writing(false);
    store.append_post(&post(2)).unwrap();
    assert_eq!(numbers(&mut store, 2), [0, 2]);
}
