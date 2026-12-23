//! The serial console of a simulated node.
use super::sim::Mesh;
use embedded_io_async::{ErrorType, Read, Write};
use std::{
    cell::RefCell, collections::VecDeque, convert::Infallible, future::poll_fn, rc::Rc, task::Poll,
};

/// CLI input that the test types into a node, and what the node answers.
#[derive(Clone, Default)]
pub struct SimConsole(pub Rc<RefCell<VecDeque<u8>>>, pub Rc<RefCell<Vec<u8>>>);

impl ErrorType for SimConsole {
    type Error = Infallible;
}

impl Read for SimConsole {
    async fn read(&mut self, buffer: &mut [u8]) -> Result<usize, Infallible> {
        poll_fn(|_| match self.0.borrow_mut().pop_front() {
            Some(byte) => {
                buffer[0] = byte;
                Poll::Ready(Ok(1))
            }
            None => Poll::Pending,
        })
        .await
    }
}

impl Write for SimConsole {
    async fn write(&mut self, buffer: &[u8]) -> Result<usize, Infallible> {
        self.1.borrow_mut().extend_from_slice(buffer);
        Ok(buffer.len())
    }

    async fn flush(&mut self) -> Result<(), Infallible> {
        Ok(())
    }
}

#[test]
#[should_panic(expected = "node 0 rebooted")]
fn a_reboot_leaves_time_to_close_the_port() {
    let mut mesh = Mesh::new(1, &[], 1);
    mesh.run_ms(5_000);
    assert!(mesh.ask(0, "reboot").contains("OK - rebooting"));
    mesh.run_ms(500);
    mesh.run_ms(1_000);
}

/// The setup page can also send its settings to a repeater as commands, made by
/// `tools/console.test.mjs`. They end up as the same settings in a file do.
#[test]
fn the_setup_pages_commands() {
    use terp_repeater::app::{config::AppConfig, settings_block};
    let mut mesh = Mesh::new(1, &[], 1);
    mesh.run_ms(5_000);
    mesh.ask(0, "region put old");
    // The simulated board has no Wi-Fi.
    let wifi = |line: &str| line.starts_with("set wifi.") || line.starts_with("wifi.");
    let commands = include_str!("../setup-page/nl-pasted.commands");
    for line in commands.lines().filter(|line| !wifi(line)) {
        let answer = mesh.ask(0, line);
        assert!(
            answer.contains("OK") || answer.contains("Default scope is"),
            "{line}: {answer}"
        );
    }

    let block = settings_block::filled(include_bytes!("../setup-page/nl-pasted.conf")).unwrap();
    let mut from_file = AppConfig::generated_defaults([7; 32]);
    from_file.apply_settings_block(&block).unwrap();
    let mine = |line: &&str| !wifi(line) && !line.starts_with("identity.seed");
    let from_file = from_file.export_config(false);
    let from_file: Vec<_> = from_file.lines().filter(mine).collect();
    let answer = mesh.ask(0, "export config all");
    let sent: Vec<_> = answer.lines().map(str::trim).filter(mine).collect();
    for line in &from_file {
        assert!(sent.contains(line), "{line} is not in {answer}");
    }
    assert!(!answer.contains("region.old"), "{answer}");
}
