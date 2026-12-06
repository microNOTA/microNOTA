// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The page's CalDAV look in the `World`: the application's `Effect::ConnProbe`
//! runs the job over `dav` (a [`FakeDav`] the test sets; none is a server nobody answers for) and answers `Event::ConnProbe`
//! after `probe_time` of virtual time, holding one TLS client meanwhile. The jobs are kept in `probes` for a test to read (the
//! typed password included, as the executor's thread gets it); a password never reaches a fake server.

use nota_core::app::Event;
use nota_core::connect::caldav::{Cause, Probe, Probed};
use nota_core::connect::Secret;

use super::World;

impl World {
    pub(super) fn conn_probe(&mut self, job: Probe) {
        self.tls.open();
        let own = self.conn_secrets[usize::from(job.slot.number()) - 1]
            .as_ref()
            .and_then(|s| Secret::from_text(s.expose()).ok());
        let done = match self.dav.as_mut() {
            Some(dav) => job.run(dav, own.as_ref()),
            None => Probed {
                slot: job.slot,
                result: Err(Cause::Unreachable),
            },
        };
        self.probes.push(job);
        let at = self.now().saturating_add(self.probe_time);
        self.schedule(at, Event::ConnProbe(Box::new(done)));
    }
}
