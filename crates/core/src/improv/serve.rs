// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Improv reader's loop without its I/O: [`serve`]
//! feeds a [`Console`]'s bytes to a [`Session`], writes what it answers, carries out its one `Join`
//! through [`Setup::join`], and ends when [`setup::reached`] says the first setup is done. The
//! facts are asked again at every pass: the page may finish the setup while the loop waits. The
//! platform supplies the port and the join; nothing here prints a network name or password.

use super::{Output, Session};
use crate::settings::NetworkInput;
use crate::setup::{self, Facts};

/// The most bytes one pass takes from the console.
pub const CHUNK: usize = 64;

/// The serial line: a blocking read with its own short wait, and a write.
pub trait Console {
    /// Waits for bytes (the implementation bounds the wait) and returns how many came; 0 is none.
    fn read(&mut self, buf: &mut [u8; CHUNK]) -> usize;
    /// Writes one answer, whole.
    fn write(&mut self, bytes: &[u8]);
}

/// What the loop asks of the device.
pub trait Setup {
    /// What the settings hold now; a value that cannot be read counts as not set.
    fn facts(&mut self) -> Facts;
    /// Joins the network, saves it and sets the clock: the page's address when all worked, `None`
    /// when the join failed or the network could not be saved (nothing is kept then).
    fn join(&mut self, network: NetworkInput) -> Option<String>;
}

/// Serves the console until the first setup is reached.
pub fn serve(session: &mut Session, console: &mut impl Console, device: &mut impl Setup) {
    let mut buf = [0u8; CHUNK];
    while !setup::reached(&device.facts()) {
        let n = console.read(&mut buf).min(CHUNK);
        for output in session.feed(&buf[..n]) {
            match output {
                Output::Send(bytes) => console.write(&bytes),
                Output::Join(network) => {
                    let bytes = match device.join(network) {
                        Some(url) => session.joined(&url),
                        None => session.join_failed(),
                    };
                    console.write(&bytes);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::improv::{encode, kind, State};
    use std::collections::VecDeque;

    const SSID: &str = "HomeNet";
    const PASSWORD: &str = "hunter2hunter2";

    /// A request frame: the command, then its length and data.
    fn rpc(command: u8, data: &[u8]) -> Vec<u8> {
        let mut body = vec![command, data.len() as u8];
        body.extend_from_slice(data);
        encode(kind::RPC_COMMAND, &body)
    }

    fn wifi(ssid: &str, pass: &str) -> Vec<u8> {
        let mut data = vec![ssid.len() as u8];
        data.extend_from_slice(ssid.as_bytes());
        data.push(pass.len() as u8);
        data.extend_from_slice(pass.as_bytes());
        rpc(0x01, &data)
    }

    /// Plays a script of chunks; asking for more than the script holds is a failed test, so a loop
    /// that does not end cannot hang one.
    struct Script {
        chunks: VecDeque<Vec<u8>>,
        written: Vec<Vec<u8>>,
    }

    impl Script {
        fn new(chunks: &[Vec<u8>]) -> Script {
            Script {
                chunks: chunks.iter().cloned().collect(),
                written: Vec::new(),
            }
        }
    }

    impl Console for Script {
        fn read(&mut self, buf: &mut [u8; CHUNK]) -> usize {
            let chunk = self
                .chunks
                .pop_front()
                .expect("the loop outlived its script");
            buf[..chunk.len()].copy_from_slice(&chunk);
            chunk.len()
        }

        fn write(&mut self, bytes: &[u8]) {
            self.written.push(bytes.to_vec());
        }
    }

    /// The facts as the settings hold them: they change after `flips` reads of them.
    struct Device {
        reads: usize,
        flips: usize,
        after: Facts,
        url: Option<&'static str>,
        joined: Vec<NetworkInput>,
    }

    impl Device {
        fn new(flips: usize, after: Facts) -> Device {
            Device {
                reads: 0,
                flips,
                after,
                url: Some("http://192.168.1.7/"),
                joined: Vec::new(),
            }
        }
    }

    impl Setup for Device {
        fn facts(&mut self) -> Facts {
            self.reads += 1;
            if self.reads > self.flips {
                self.after
            } else {
                Facts::default()
            }
        }

        fn join(&mut self, network: NetworkInput) -> Option<String> {
            self.joined.push(network);
            self.url.map(str::to_string)
        }
    }

    fn both() -> Facts {
        Facts {
            password: true,
            zone: true,
            ..Facts::default()
        }
    }

    fn done() -> Facts {
        Facts {
            done: true,
            ..Facts::default()
        }
    }

    fn session() -> Session {
        Session::new("0.1.0", "nota-1a2b")
    }

    fn flat(written: &[Vec<u8>]) -> Vec<u8> {
        written.concat()
    }

    #[test]
    fn a_joined_network_is_answered_with_the_address() {
        let mut console = Script::new(&[wifi(SSID, PASSWORD), vec![]]);
        let mut device = Device::new(2, done());
        let mut session = session();
        serve(&mut session, &mut console, &mut device);
        assert_eq!(device.joined.len(), 1);
        assert_eq!(session.state(), State::Provisioned);
        let url = encode(kind::CURRENT_STATE, &[State::Provisioned as u8]);
        let bytes = flat(&console.written);
        assert!(bytes.windows(url.len()).any(|w| w == url));
        assert!(String::from_utf8_lossy(&bytes).contains("http://192.168.1.7/"));
    }

    #[test]
    fn a_failed_join_is_answered_as_one_and_the_session_is_ready_again() {
        let mut console = Script::new(&[wifi(SSID, PASSWORD), vec![]]);
        let mut device = Device::new(2, done());
        device.url = None;
        let mut session = session();
        serve(&mut session, &mut console, &mut device);
        assert_eq!(session.state(), State::Ready);
        let unable = encode(kind::ERROR_STATE, &[0x03]);
        let bytes = flat(&console.written);
        assert!(bytes.windows(unable.len()).any(|w| w == unable));
        assert!(!String::from_utf8_lossy(&bytes).contains("http://"));
    }

    #[test]
    fn the_credentials_are_never_written_back_to_the_console() {
        let mut console = Script::new(&[wifi(SSID, PASSWORD), vec![]]);
        let mut device = Device::new(2, done());
        serve(&mut session(), &mut console, &mut device);
        let text = String::from_utf8_lossy(&flat(&console.written)).into_owned();
        assert!(!text.contains(PASSWORD) && !text.contains(SSID));
    }

    #[test]
    fn a_request_split_over_reads_is_answered_once() {
        let frame = wifi(SSID, PASSWORD);
        let (a, b) = frame.split_at(20);
        let mut console = Script::new(&[a.to_vec(), vec![], b.to_vec(), vec![]]);
        let mut device = Device::new(4, done());
        serve(&mut session(), &mut console, &mut device);
        assert_eq!(device.joined.len(), 1);
    }

    #[test]
    fn the_loop_ends_as_soon_as_the_setup_is_reached_and_asks_the_facts_at_every_pass() {
        let mut console = Script::new(&[vec![], vec![], vec![]]);
        let mut device = Device::new(3, both());
        serve(&mut session(), &mut console, &mut device);
        assert_eq!(device.reads, 4);
        assert!(console.chunks.is_empty());
    }

    #[test]
    fn password_and_zone_end_the_loop_and_the_stored_mark_alone_does_too() {
        for facts in [both(), done()] {
            let mut console = Script::new(&[]);
            let mut device = Device::new(0, facts);
            serve(&mut session(), &mut console, &mut device);
            assert_eq!(device.reads, 1);
        }
    }

    #[test]
    fn the_password_alone_or_the_zone_alone_does_not_end_it() {
        for facts in [
            Facts {
                password: true,
                ..Facts::default()
            },
            Facts {
                zone: true,
                ..Facts::default()
            },
        ] {
            let mut console = Script::new(&[vec![]]);
            let mut device = Device::new(0, facts);
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                serve(&mut session(), &mut console, &mut device);
            }));
            assert!(outcome.is_err(), "the loop ended on {facts:?}");
        }
    }

    #[test]
    fn log_text_and_a_state_request_between_reads_are_answered() {
        let request = rpc(0x02, &[]);
        let mut console = Script::new(&[b"I (123) boot: line\r\n".to_vec(), request, vec![]]);
        let mut device = Device::new(3, done());
        serve(&mut session(), &mut console, &mut device);
        assert!(device.joined.is_empty());
        assert_eq!(console.written.len(), 2, "error none, then the state");
    }
}
