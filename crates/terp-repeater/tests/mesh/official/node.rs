//! Runs the official MeshCore repeater or room server as a node, through
//! `shim.cpp`. It is only built by `cargo xtask compare-official`.
use super::{SimRadio, World, identity_seed, random_seed};
use crate::console::SimConsole;
use std::{
    ffi::{CString, c_char},
    future::poll_fn,
    rc::Rc,
    task::Poll,
};

/// Of spreading factor 7 at 62.5 kHz, which `cargo xtask compare-official` sets.
const SYMBOL_MS: f64 = 2.048;
/// How much of a preamble a radio needs to notice a transmission, as in
/// `SimRadio::channel_status`.
const DETECT_MS: u64 = (4.0 * SYMBOL_MS) as u64;
/// The preamble of both firmwares.
const PREAMBLE_MS: u64 = (36.25 * SYMBOL_MS) as u64;

#[repr(C)]
struct Node {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn littlefs1_write(disk: *mut u8, path: *const c_char, data: *const u8, len: usize) -> i32;
    fn spiffs_put(
        disk: *mut u8,
        len: u32,
        path: *const c_char,
        data: *const u8,
        size: usize,
        changes: i32,
    ) -> i32;
    fn official_new(seed: *const u8, random: u32) -> *mut Node;
    fn official_delete(node: *mut Node);
    fn official_command(node: *mut Node, line: *const c_char);
    fn official_start_with_old_prefs(bytes: *const u8, len: usize);
    fn official_save_identity(node: *mut Node);
    fn official_file(path: *const c_char, bytes: *mut u8, size: usize) -> usize;
    fn official_measure(mv: u16, celsius: f32);
    fn official_receive(node: *mut Node, bytes: *const u8, len: usize);
    fn official_sent(node: *mut Node);
    fn official_loop(
        node: *mut Node,
        now: u32,
        receiving: bool,
        packet: *mut u8,
        airtime_ms: *mut u32,
        pending: *mut bool,
    ) -> usize;
}

unsafe extern "C" {
    fn official_room_new(seed: *const u8, random: u32) -> *mut Node;
    fn official_room_delete(node: *mut Node);
    fn official_room_command(node: *mut Node, line: *const c_char);
    fn official_room_receive(node: *mut Node, bytes: *const u8, len: usize);
    fn official_room_sent(node: *mut Node);
    fn official_room_loop(
        node: *mut Node,
        now: u32,
        receiving: bool,
        packet: *mut u8,
        airtime_ms: *mut u32,
        pending: *mut bool,
    ) -> usize;
}

/// How to run one of the two.
struct Calls {
    new: unsafe extern "C" fn(*const u8, u32) -> *mut Node,
    delete: unsafe extern "C" fn(*mut Node),
    command: unsafe extern "C" fn(*mut Node, *const c_char),
    receive: unsafe extern "C" fn(*mut Node, *const u8, usize),
    sent: unsafe extern "C" fn(*mut Node),
    main_loop: unsafe extern "C" fn(*mut Node, u32, bool, *mut u8, *mut u32, *mut bool) -> usize,
}

static REPEATER: Calls = Calls {
    new: official_new,
    delete: official_delete,
    command: official_command,
    receive: official_receive,
    sent: official_sent,
    main_loop: official_loop,
};

static ROOM: Calls = Calls {
    new: official_room_new,
    delete: official_room_delete,
    command: official_room_command,
    receive: official_room_receive,
    sent: official_room_sent,
    main_loop: official_room_loop,
};

struct Official(*mut Node, &'static Calls);

impl Drop for Official {
    fn drop(&mut self) {
        unsafe { (self.1.delete)(self.0) }
    }
}

/// The files it has written after these commands.
pub fn files_after(seed: [u8; 32], commands: &[&str], paths: &[&str]) -> Vec<Vec<u8>> {
    let node = Official(unsafe { official_new(seed.as_ptr(), 1) }, &REPEATER);
    unsafe { official_save_identity(node.0) };
    for command in commands {
        let command = CString::new(*command).unwrap();
        unsafe { official_command(node.0, command.as_ptr()) };
    }
    // It writes contacts a few seconds later.
    let mut packet = [0; 255];
    unsafe {
        official_loop(
            node.0,
            60_000,
            false,
            packet.as_mut_ptr(),
            &mut 0,
            &mut false,
        )
    };
    paths.iter().map(|path| file(path)).collect()
}

/// Writes a file as it does on nRF boards. `disk` is their 28 KiB of storage.
pub fn write_nrf_file(disk: &mut [u8], name: &str, data: &[u8]) {
    assert_eq!(disk.len(), 7 * 4096);
    let name = CString::new(name).unwrap();
    let error =
        unsafe { littlefs1_write(disk.as_mut_ptr(), name.as_ptr(), data.as_ptr(), data.len()) };
    assert_eq!(error, 0);
}

/// Replaces or removes a file as it does on ESP32 boards. `disk` is a SPIFFS
/// partition. With `changes` the power fails after that many writes and erases,
/// and this is false.
pub fn put_esp_file(
    disk: &mut [u8],
    path: &str,
    data: Option<&[u8]>,
    changes: Option<i32>,
) -> bool {
    let path = CString::new(path).unwrap();
    let (bytes, size) = data.map_or((std::ptr::null(), 0), |data| (data.as_ptr(), data.len()));
    let result = unsafe {
        spiffs_put(
            disk.as_mut_ptr(),
            disk.len() as u32,
            path.as_ptr(),
            bytes,
            size,
            changes.unwrap_or(-1),
        )
    };
    assert!(result >= 0, "{path:?}");
    result == 0
}

/// What it makes of settings in its old format.
pub fn new_prefs(old: &[u8]) -> Vec<u8> {
    unsafe { official_start_with_old_prefs(old.as_ptr(), old.len()) };
    file("/prefs.json")
}

fn file(path: &str) -> Vec<u8> {
    let path = CString::new(path).unwrap();
    let mut bytes = vec![0; 16384];
    let len = unsafe { official_file(path.as_ptr(), bytes.as_mut_ptr(), bytes.len()) };
    bytes.truncate(len);
    bytes
}

pub async fn run(world: Rc<World>, node: usize, seed: u32, console: SimConsole, room: bool) {
    let calls = if room { &ROOM } else { &REPEATER };
    let identity = identity_seed(seed, node);
    let new = unsafe { (calls.new)(identity.as_ptr(), random_seed(seed, node)) };
    let official = Official(new, calls);
    let mut radio = SimRadio::new(world.clone(), node);
    let mut line = Vec::new();
    // When its transmission ends, and when its radio last started to listen.
    let mut sending_until = None;
    let mut listening_since = 0;
    let mut next_loop = 0;
    poll_fn(|_| {
        let now = world.now.get();
        while let Some(byte) = console.0.borrow_mut().pop_front() {
            if byte == b'\r' {
                let command = CString::new(std::mem::take(&mut line)).unwrap();
                unsafe { (calls.command)(official.0, command.as_ptr()) };
                next_loop = now;
            } else {
                line.push(byte);
            }
        }
        if sending_until.is_some_and(|end| end <= now) {
            sending_until = None;
            listening_since = now;
            unsafe { (calls.sent)(official.0) };
            next_loop = now;
        }
        radio.collect();
        let (mv, celsius) = world
            .measured
            .get()
            .map_or((4000, f32::NAN), |(mv, tenths)| {
                (mv, f32::from(tenths) / 10.0)
            });
        unsafe { official_measure(mv, celsius) };
        while now >= next_loop || !radio.inbox.is_empty() {
            if let Some(index) = radio.inbox.pop_front() {
                let bytes = &world.sent.borrow()[index].bytes;
                unsafe { (calls.receive)(official.0, bytes.as_ptr(), bytes.len()) };
            }
            // Its radio reports a packet from the preamble on, if it was
            // listening then. It doesn't scan the channel by default.
            let mut receiving = false;
            let sent = world.sent.borrow();
            for packet in &sent[world.on_air_from(&sent, now)..] {
                if packet.end > now
                    && packet.start + DETECT_MS <= now
                    && world.hears(node, packet.from)
                {
                    receiving |= listening_since + DETECT_MS <= packet.start + PREAMBLE_MS
                        && listening_since + DETECT_MS <= now;
                }
            }
            drop(sent);
            let mut packet = [0; 255];
            let (mut airtime_ms, mut pending) = (0, false);
            let len = unsafe {
                (calls.main_loop)(
                    official.0,
                    now as u32,
                    receiving,
                    packet.as_mut_ptr(),
                    &mut airtime_ms,
                    &mut pending,
                )
            };
            if len > 0 {
                sending_until = Some(world.transmit(node, &packet[..len], airtime_ms));
            }
            // It runs its loop all the time. Without anything to send, only its
            // slow timers need that.
            next_loop = now + if pending { 1 } else { 100 };
            world.deadlines.borrow_mut().insert(next_loop);
        }
        Poll::Pending
    })
    .await
}
