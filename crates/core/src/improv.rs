// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Improv Wi-Fi over serial, version 1: the pure half of the USB setup.
//!
//! [`Parser`] cuts frames (`IMPROV`, version, type, length, data, checksum = the byte sum) out of a
//! console stream that also carries log text, and resynchronises after a bad one. [`Request::parse`]
//! reads an RPC command; [`Session`] is the protocol's state machine: bytes in, [`Output`]s out
//! (frames to write and one [`Output::Join`] for the caller to carry out, then [`Session::joined`]
//! or [`Session::join_failed`]); [`serve`] is the reader's loop over a [`Console`] and a [`Setup`].
//! Nothing here prints the network name or password.

use crate::settings::{Invalid, NetworkInput};

/// The first six bytes of every frame.
pub const HEADER: &[u8; 6] = b"IMPROV";
/// The only protocol version we speak; a frame of another version is skipped.
pub const VERSION: u8 = 1;
/// Frame bytes around the data: header, version, type, length and checksum.
pub const OVERHEAD: usize = HEADER.len() + 3 + 1;
/// The length byte allows at most this many data bytes.
pub const MAX_DATA: usize = 255;
/// Most bytes a [`Parser`] holds: one whole frame.
pub const MAX_FRAME: usize = OVERHEAD + MAX_DATA;

/// The `device info` strings that are the same on every device.
pub const FIRMWARE_NAME: &str = "microNOTA";
pub const CHIP: &str = "ESP32-S3";

/// Packet types.
pub mod kind {
    pub const CURRENT_STATE: u8 = 0x01;
    pub const ERROR_STATE: u8 = 0x02;
    pub const RPC_COMMAND: u8 = 0x03;
    pub const RPC_RESULT: u8 = 0x04;
}

/// RPC command IDs we answer; any other is [`ErrorState::UnknownCommand`].
pub mod command {
    pub const WIFI_SETTINGS: u8 = 0x01;
    pub const CURRENT_STATE: u8 = 0x02;
    pub const DEVICE_INFO: u8 = 0x03;
}

/// The provisioning state a client is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Stopped = 0x00,
    Ready = 0x02,
    Provisioning = 0x03,
    Provisioned = 0x04,
}

/// The error state a client is told; `None` is sent first by every valid RPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorState {
    None = 0x00,
    InvalidRpc = 0x01,
    UnknownCommand = 0x02,
    UnableToConnect = 0x03,
    BadHostname = 0x05,
    Unknown = 0xFF,
}

/// One checked frame: its type byte and data, header, version and checksum already taken off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub kind: u8,
    pub data: Vec<u8>,
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0u8, |sum, b| sum.wrapping_add(*b))
}

/// A frame ready to write. `data` is cut to [`MAX_DATA`]; every caller in this module is below it.
pub fn encode(kind: u8, data: &[u8]) -> Vec<u8> {
    let data = &data[..data.len().min(MAX_DATA)];
    let mut frame = Vec::with_capacity(OVERHEAD + data.len());
    frame.extend_from_slice(HEADER);
    frame.push(VERSION);
    frame.push(kind);
    frame.push(data.len() as u8);
    frame.extend_from_slice(data);
    frame.push(checksum(&frame));
    frame
}

/// An RPC result: the command answered, then the strings, each with its length. A string that
/// does not fit the 255 data bytes is left out.
pub fn encode_result(command: u8, strings: &[&str]) -> Vec<u8> {
    let mut body = Vec::new();
    for s in strings {
        let bytes = s.as_bytes();
        if body.len() + 1 + bytes.len() > MAX_DATA - 2 {
            continue;
        }
        body.push(bytes.len() as u8);
        body.extend_from_slice(bytes);
    }
    let mut data = vec![command, body.len() as u8];
    data.extend_from_slice(&body);
    encode(kind::RPC_RESULT, &data)
}

fn is_header_prefix(rest: &[u8]) -> bool {
    let n = rest.len().min(HEADER.len());
    rest[..n] == HEADER[..n]
}

enum Step {
    Packet(Packet),
    /// A candidate was dropped; look again at what is left.
    Skipped,
    NeedMore,
}

/// Cuts frames out of the byte stream. Log text between frames is dropped; a frame
/// of another version or with a wrong checksum is dropped one byte at a time, so a good frame
/// inside it is still found. Holds at most [`MAX_FRAME`] bytes between calls.
#[derive(Debug, Default)]
pub struct Parser {
    buf: Vec<u8>,
}

impl Parser {
    pub fn new() -> Parser {
        Parser::default()
    }

    /// Takes the next bytes and returns every frame they completed, in order.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Packet> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            match self.step() {
                Step::Packet(p) => out.push(p),
                Step::Skipped => {}
                Step::NeedMore => return out,
            }
        }
    }

    fn step(&mut self) -> Step {
        let start = (0..self.buf.len())
            .find(|&i| self.buf[i] == HEADER[0] && is_header_prefix(&self.buf[i..]));
        let Some(start) = start else {
            self.buf.clear();
            return Step::NeedMore;
        };
        self.buf.drain(..start);
        let Some(&version) = self.buf.get(HEADER.len()) else {
            return Step::NeedMore;
        };
        if version != VERSION {
            self.buf.drain(..1);
            return Step::Skipped;
        }
        let Some(&len) = self.buf.get(HEADER.len() + 2) else {
            return Step::NeedMore;
        };
        let total = OVERHEAD + usize::from(len);
        if self.buf.len() < total {
            return Step::NeedMore;
        }
        if checksum(&self.buf[..total - 1]) != self.buf[total - 1] {
            self.buf.drain(..1);
            return Step::Skipped;
        }
        let packet = Packet {
            kind: self.buf[HEADER.len() + 1],
            data: self.buf[HEADER.len() + 3..total - 1].to_vec(),
        };
        self.buf.drain(..total);
        Step::Packet(packet)
    }
}

/// A client's RPC command, read from a [`Packet`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    CurrentState,
    DeviceInfo,
    /// The network to join; a name or password we cannot save is the `Err`, which is answered as
    /// a failed join (nothing saved).
    Wifi(Result<NetworkInput, Invalid>),
}

fn take<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
    let (&len, rest) = data.split_first()?;
    let (field, rest) = rest.split_at_checked(usize::from(len))?;
    *data = rest;
    Some(field)
}

fn wifi_settings(mut data: &[u8]) -> Option<Request> {
    let ssid = std::str::from_utf8(take(&mut data)?).ok()?;
    let pass = std::str::from_utf8(take(&mut data)?).ok()?;
    data.is_empty()
        .then(|| Request::Wifi(NetworkInput::parse(ssid, pass)))
}

impl Request {
    /// `Err` is what to tell the client: a malformed command or one we do not implement. A packet
    /// that is not an RPC command is `InvalidRpc` too (the caller skips those).
    pub fn parse(packet: &Packet) -> Result<Request, ErrorState> {
        if packet.kind != kind::RPC_COMMAND {
            return Err(ErrorState::InvalidRpc);
        }
        let [id, len, data @ ..] = packet.data.as_slice() else {
            return Err(ErrorState::InvalidRpc);
        };
        if usize::from(*len) != data.len() {
            return Err(ErrorState::InvalidRpc);
        }
        match *id {
            command::WIFI_SETTINGS => wifi_settings(data).ok_or(ErrorState::InvalidRpc),
            command::CURRENT_STATE if data.is_empty() => Ok(Request::CurrentState),
            command::DEVICE_INFO if data.is_empty() => Ok(Request::DeviceInfo),
            command::CURRENT_STATE | command::DEVICE_INFO => Err(ErrorState::InvalidRpc),
            _ => Err(ErrorState::UnknownCommand),
        }
    }
}

/// What the caller does after [`Session::feed`], in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// Write these bytes (one frame) to the console.
    Send(Vec<u8>),
    /// Join this network (the join, the clock sync, then the page's address), save it on
    /// success, then call [`Session::joined`] or [`Session::join_failed`] and write the bytes.
    Join(NetworkInput),
}

/// The protocol's state machine for one console. It starts `Ready`.
#[derive(Debug)]
pub struct Session {
    parser: Parser,
    state: State,
    version: String,
    device_name: String,
    url: Option<String>,
}

impl Session {
    /// `version` is the firmware version and `device_name` the name the page announces.
    pub fn new(version: &str, device_name: &str) -> Session {
        Session {
            parser: Parser::new(),
            state: State::Ready,
            version: version.to_string(),
            device_name: device_name.to_string(),
            url: None,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    fn state_frame(&self) -> Output {
        Output::Send(encode(kind::CURRENT_STATE, &[self.state as u8]))
    }

    fn error_frame(error: ErrorState) -> Output {
        Output::Send(encode(kind::ERROR_STATE, &[error as u8]))
    }

    fn url_frame(&self) -> Vec<u8> {
        let url = self.url.as_deref().unwrap_or("");
        encode_result(command::WIFI_SETTINGS, &[url])
    }

    /// Takes console bytes. Frames that are not RPC commands are ignored; every valid RPC is
    /// answered with the error state `None` first (the protocol's rule), every bad one with its
    /// error state.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Output> {
        let mut out = Vec::new();
        for packet in self.parser.feed(bytes) {
            if packet.kind != kind::RPC_COMMAND {
                continue;
            }
            match Request::parse(&packet) {
                Err(error) => out.push(Session::error_frame(error)),
                Ok(request) => {
                    out.push(Session::error_frame(ErrorState::None));
                    self.answer(request, &mut out);
                }
            }
        }
        out
    }

    fn answer(&mut self, request: Request, out: &mut Vec<Output>) {
        match request {
            Request::CurrentState => {
                out.push(self.state_frame());
                if self.state == State::Provisioned {
                    out.push(Output::Send(self.url_frame()));
                }
            }
            Request::DeviceInfo => {
                let strings = [FIRMWARE_NAME, &self.version, CHIP, &self.device_name];
                out.push(Output::Send(encode_result(command::DEVICE_INFO, &strings)));
            }
            Request::Wifi(_) if self.state == State::Provisioning => out.push(self.state_frame()),
            Request::Wifi(Err(_)) => out.push(Session::error_frame(ErrorState::UnableToConnect)),
            Request::Wifi(Ok(network)) => {
                self.state = State::Provisioning;
                self.url = None;
                out.push(self.state_frame());
                out.push(Output::Join(network));
            }
        }
    }

    /// The join worked: the frames to write are the new state and the result with the page's
    /// address (`http://<address>/`).
    pub fn joined(&mut self, url: &str) -> Vec<u8> {
        self.state = State::Provisioned;
        self.url = Some(url.to_string());
        let mut bytes = encode(kind::CURRENT_STATE, &[self.state as u8]);
        bytes.extend(self.url_frame());
        bytes
    }

    /// The join failed (or the network could not be saved): the error state, then `Ready` again.
    pub fn join_failed(&mut self) -> Vec<u8> {
        self.state = State::Ready;
        self.url = None;
        let mut bytes = encode(kind::ERROR_STATE, &[ErrorState::UnableToConnect as u8]);
        bytes.extend(encode(kind::CURRENT_STATE, &[self.state as u8]));
        bytes
    }
}

mod serve;
pub use serve::{serve, Console, Setup, CHUNK};

#[cfg(test)]
mod tests;
