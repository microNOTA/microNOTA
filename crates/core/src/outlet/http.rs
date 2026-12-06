// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the platform needs to know to send an outlet request, as pure rules:
//! the headers of a request, and how the flags of
//! a failed TLS handshake tell a clock that is wrong from a certificate that does not verify.
//!
//! Nothing here holds a URL: the token enters [`headers`] as text and leaves it in the
//! `Authorization` pair only.
//!
//! `Req` is the `X-Nota-Kind` word and `headers(req, token, content_type, version)` makes the five headers of
//! an outlet request; `cert_flags` gives `CertFlags::{Clean, Time, Unverified}`, a clock that is wrong told
//! apart from a certificate that does not verify. `Epoch::drawn(radio_has_run, bits)` lives in `outlet/state`.

use super::phase::Sent;
use crate::params::K_OUT_FORMAT;
use crate::transcribe::request::authorization;

/// Which request it is: the `X-Nota-Kind` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Req {
    Delivery,
    Pull,
    /// The page's Send test.
    Test,
    Audio,
}

impl Req {
    /// The header's word.
    pub const fn word(self) -> &'static str {
        match self {
            Req::Delivery => "delivery",
            Req::Pull => "pull",
            Req::Test => "test",
            Req::Audio => "audio",
        }
    }

    pub const fn of(sent: Sent) -> Req {
        match sent {
            Sent::Delivery => Req::Delivery,
            Sent::Pull => Req::Pull,
            Sent::Test => Req::Test,
            Sent::Audio(_) => Req::Audio,
        }
    }
}

/// The `Content-Type` of a JSON body (a delivery, a pull and a test).
pub const JSON: &str = "application/json";

/// The five headers of a request: `Authorization: Bearer <token>`, `Content-Type`,
/// `X-Nota-Format`, `X-Nota-Kind` and `User-Agent: microNOTA/<version>`.
pub fn headers(
    req: Req,
    token: &str,
    content_type: &str,
    version: &str,
) -> [(&'static str, String); 5] {
    [
        ("Authorization", authorization(token)),
        ("Content-Type", content_type.to_string()),
        ("X-Nota-Format", K_OUT_FORMAT.to_string()),
        ("X-Nota-Kind", req.word().to_string()),
        ("User-Agent", format!("microNOTA/{version}")),
    ]
}

/// mbedTLS `MBEDTLS_X509_BADCERT_EXPIRED` and `…_FUTURE`: the certificate is outside its dates.
const BADCERT_EXPIRED: u32 = 0x01;
const BADCERT_FUTURE: u32 = 0x200;

/// What the verification flags of a failed handshake say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CertFlags {
    /// No flag: the failure was not a verification (a reset, a timeout, a protocol error).
    Clean,
    /// The certificate is not valid yet or has expired: most likely the device's clock (a try again after the
    /// next clock sync).
    Time,
    /// Any other flag (not trusted, the name does not match, revoked, a bad signature): the
    /// certificate does not verify, which is a problem of the setup.
    Unverified,
}

/// The rule of [`CertFlags`]; a flag set that holds a date fault counts as that, whatever else is
/// set (a wrong clock also makes a chain look untrusted).
pub const fn cert_flags(flags: i32) -> CertFlags {
    let bits = flags as u32;
    if bits & (BADCERT_EXPIRED | BADCERT_FUTURE) != 0 {
        CertFlags::Time
    } else if bits != 0 {
        CertFlags::Unverified
    } else {
        CertFlags::Clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::RecordingId;

    fn pair<'a>(set: &'a [(&'static str, String); 5], name: &str) -> &'a str {
        &set.iter().find(|(n, _)| *n == name).expect("header").1
    }

    #[test]
    fn a_request_carries_the_five_headers_of_the_plan() {
        let set = headers(Req::Delivery, "tok-1", JSON, "0.1.0");
        assert_eq!(pair(&set, "Authorization"), "Bearer tok-1");
        assert_eq!(pair(&set, "Content-Type"), "application/json");
        assert_eq!(pair(&set, "X-Nota-Format"), "1");
        assert_eq!(pair(&set, "X-Nota-Kind"), "delivery");
        assert_eq!(pair(&set, "User-Agent"), "microNOTA/0.1.0");
    }

    #[test]
    fn the_token_is_in_the_authorization_header_only() {
        let set = headers(Req::Pull, "s3cr3t", JSON, "0.1.0");
        for (name, value) in &set {
            assert_eq!(value.contains("s3cr3t"), *name == "Authorization", "{name}");
        }
    }

    #[test]
    fn each_request_has_its_kind_word() {
        let id = RecordingId::new(7).expect("id");
        assert_eq!(Req::of(Sent::Delivery).word(), "delivery");
        assert_eq!(Req::of(Sent::Pull).word(), "pull");
        assert_eq!(Req::of(Sent::Test).word(), "test");
        assert_eq!(Req::of(Sent::Audio(id)).word(), "audio");
        assert_eq!(Req::Test.word(), "test");
    }

    #[test]
    fn a_date_fault_is_the_clock_and_any_other_flag_is_the_certificate() {
        assert_eq!(cert_flags(0), CertFlags::Clean);
        assert_eq!(cert_flags(0x01), CertFlags::Time, "expired");
        assert_eq!(cert_flags(0x200), CertFlags::Time, "not valid yet");
        assert_eq!(cert_flags(0x08), CertFlags::Unverified, "not trusted");
        assert_eq!(cert_flags(0x04), CertFlags::Unverified, "name mismatch");
        assert_eq!(
            cert_flags(0x08 | 0x01),
            CertFlags::Time,
            "a wrong clock wins"
        );
        assert_eq!(
            cert_flags(i32::MIN),
            CertFlags::Unverified,
            "the sign bit is a flag"
        );
    }
}
