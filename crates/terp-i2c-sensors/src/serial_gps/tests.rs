use super::*;
use std::{cell::RefCell, collections::VecDeque, format, rc::Rc, string::String, vec::Vec};

extern crate std;

/// What the port still gives; an error for each `None`, then nothing any more.
#[derive(Clone, Default)]
struct Port(Rc<RefCell<VecDeque<Option<u8>>>>);

impl Port {
    fn hears(&self, text: &str) {
        self.0.borrow_mut().extend(text.bytes().map(Some));
    }
}

#[derive(Debug)]
struct Framing;

impl core::fmt::Display for Framing {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("framing")
    }
}

impl core::error::Error for Framing {}

impl embedded_io_async::Error for Framing {
    fn kind(&self) -> embedded_io_async::ErrorKind {
        embedded_io_async::ErrorKind::Other
    }
}

impl embedded_io_async::ErrorType for Port {
    type Error = Framing;
}

impl Read for Port {
    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Framing> {
        let mut count = 0;
        while count < buffer.len() {
            let next = self.0.borrow_mut().pop_front();
            match next {
                Some(Some(byte)) => {
                    buffer[count] = byte;
                    count += 1;
                }
                Some(None) => return Err(Framing),
                // As the nRF does, wait for a full buffer.
                None => core::future::pending().await,
            }
        }
        Ok(count)
    }
}

/// Time passes only when nothing else can happen.
struct Clock;

impl DelayNs for Clock {
    async fn delay_ns(&mut self, _: u32) {
        for _ in 0..1_000 {
            yield_now().await;
        }
    }
}

fn sentence(text: &str) -> String {
    let sum = text.bytes().fold(0, |sum, byte| sum ^ byte);
    // The filler gets the last bytes past the port's buffer.
    format!("${text}*{sum:02X}\r\n{}", "\n".repeat(CHUNK))
}

/// Made-up coordinates: 1°14.0741' N, 2°20.7407' W, 12.34 m.
const FIX: &str = "GNGGA,120000.00,0114.0741,N,00220.7407,W,1,07,1.0,12.34,M,0.0,M,,";
const NO_FIX: &str = "GNGGA,120000.00,,,,,0,00,99.9,,M,,M,,";
const POSITION: SensorValue = SensorValue::Gps([12_345, -23_456, 1_234]);

async fn read(gps: &mut SerialGps<Port, Clock>) -> Vec<(u8, SensorValue)> {
    let mut readings = SensorReadings::default();
    gps.sample(&mut readings).await;
    readings.iter().map(|r| (r.channel, r.value)).collect()
}

#[test]
fn reports_a_fix_and_keeps_it_when_the_fix_goes() {
    embassy_futures::block_on(async {
        let port = Port::default();
        let mut gps = SerialGps::new(port.clone(), Clock);
        // The end of a sentence, an error, a wrong checksum, then a sound one.
        port.hears(",M,,*47\r\n$GNRMC,1*00\r\n");
        port.0.borrow_mut().push_back(None);
        port.hears(&sentence(NO_FIX));
        gps.set_gps(true).await;
        assert_eq!(gps.gps(), Some(GpsStatus { satellites: None }));

        port.hears(&sentence(NO_FIX));
        assert_eq!(read(&mut gps).await, []);
        port.hears(&(sentence("GNRMC,120000.00,V,,,,,,,,,,N") + &sentence(FIX)));
        assert_eq!(read(&mut gps).await, [(1, POSITION)]);
        assert_eq!(
            gps.gps(),
            Some(GpsStatus {
                satellites: Some(7)
            })
        );
        port.hears(&sentence(NO_FIX));
        assert_eq!(read(&mut gps).await, [(1, POSITION)]);
        assert_eq!(gps.gps(), Some(GpsStatus { satellites: None }));
        // And when it says nothing at all.
        assert_eq!(read(&mut gps).await, [(1, POSITION)]);

        gps.set_gps(false).await;
        port.hears(&sentence(FIX));
        assert_eq!(read(&mut gps).await, []);
        gps.set_gps(true).await;
        assert_eq!(read(&mut gps).await, [(1, POSITION)]);
    });
}

#[test]
fn an_empty_slot_is_given_up_on() {
    embassy_futures::block_on(async {
        // Silent, noisy, or with errors without end.
        for noise in [None, Some(Some(0xff)), Some(Some(b'$')), Some(None)] {
            let port = Port::default();
            let mut gps = SerialGps::new(port.clone(), Clock);
            for _ in 0..LOOKS {
                port.0.borrow_mut().clear();
                port.0
                    .borrow_mut()
                    .extend(noise.iter().cycle().take(10_000));
                gps.set_gps(true).await;
                assert_eq!(gps.gps(), None);
            }
            port.0.borrow_mut().clear();
            port.hears(&sentence(FIX));
            let waiting = port.0.borrow().len();
            assert_eq!(read(&mut gps).await, []);
            assert_eq!(port.0.borrow().len(), waiting, "no longer listens");
        }
    });
}

#[test]
fn a_receiver_that_starts_slowly_is_found() {
    embassy_futures::block_on(async {
        let port = Port::default();
        let mut gps = SerialGps::new(port.clone(), Clock);
        gps.set_gps(true).await;
        assert_eq!(gps.gps(), None);
        port.hears(&(sentence(NO_FIX) + &sentence(FIX)));
        assert_eq!(read(&mut gps).await, [(1, POSITION)]);
    });
}

#[test]
fn reads_every_kind_of_position() {
    let position = |text: &str| gga(text.as_bytes()).unwrap().map(|(position, _)| position);
    assert_eq!(
        position("GPGGA,1,9000.0000,S,18000.00000,E,2,12,1,-10.129,M"),
        Some([-900_000, 1_800_000, -1_012])
    );
    assert_eq!(
        position("BDGGA,,0000.0059,N,00000.0061,W,5,1,,0,M"),
        Some([0, -1, 0])
    );
    for bad in [
        "GPGGA",
        "GPGGA,1,0114.0741,N,00220.7407,W,0,07,1.0,12.3,M",
        "GPGGA,1,0114.0741,N,00220.7407,W,8,07,1.0,12.3,M",
        "GPGGA,1,0114.0741,N,00220.7407,W,1,00,1.0,12.3,M",
        "GPGGA,1,0114.0741,E,00220.7407,W,1,07,1.0,12.3,M",
        "GPGGA,1,0114.0x41,N,00220.7407,W,1,07,1.0,12.3,M",
        "GPGGA,1,99999999999999999999,N,00220.7407,W,1,07,1.0,12.3,M",
        "GPGGA,1,0114.0741,N,00220.7407,W,1,07,1.0,,M",
    ] {
        assert_eq!(position(bad), None, "{bad}");
    }
    assert_eq!(gga(b"GPRMC,1"), None);
    assert_eq!(gga(b"\xff"), None);
}
