// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The connectors' NVS keys in the encrypted settings: `c1`/`c2` (the row's blob), `c1s`/`c2s` (its secret), `gcid`/`mcid` (the
//! client ids), `mten` (Microsoft's tenant) and `gcsec` (Google's client secret, if the provider needs one). The rules are `nota_core::connect`'s (`ConnSettings`,
//! `ClientIds`, `Secret`, `Slot::secret_owner`); this file only moves bytes.
//!
//! A damaged or foreign blob reads as *not connected*, a stored client id that fails its check as not set, a secret that fails its
//! check as none; nothing here returns `Corrupt`. Secrets are read into zeroed buffers that are wiped after, compared before a
//! write (an equal value is not written) and never logged. The callers write on the page's save or when a token answer
//! arrives (once per phase for a renewed refresh token), never per request.
//!
//! A Tasks row on the Calendar row's account (`same_account`) has no `c2s`: its secret is `c1s`, so [`PlatformSettings::conn_secret`] and
//! [`PlatformSettings::set_conn_secret`] go through [`Slot::secret_owner`], and [`PlatformSettings::disconnect`] of the Calendar row hands
//! the shared secret to the Tasks row first.

use nota_core::connect::{
    ClientIds, ConnSettings, Kind, Secret as ConnSecret, Slot, BLOB_MAX, CLIENT_ID_MAX, TENANT_MAX,
};
use nota_core::params::K_CONN_SECRET_MAX;
use nota_core::ports::SettingsError;
use nota_core::settings::Wipe;

use super::{storage, PlatformSettings};

/// Google's client secret (a text; absent = none). Secret like the others.
pub const KEY_GOOGLE_SECRET: &str = "gcsec";

impl PlatformSettings {
    /// The row's settings, `None` when the row is not connected or its blob is damaged (the defect's name is logged, never the blob).
    pub fn conn_settings(&mut self, slot: Slot) -> Result<Option<ConnSettings>, SettingsError> {
        let key = slot.settings_key();
        let nvs = self.open()?;
        let Some(len) = nvs.blob_len(key).map_err(storage)? else {
            return Ok(None);
        };
        if len > BLOB_MAX {
            log::warn!(
                "settings: connection {} unreadable (too_large)",
                slot.number()
            );
            return Ok(None);
        }
        let mut buf = vec![0u8; len];
        let Some(blob) = nvs.get_blob(key, &mut buf).map_err(storage)? else {
            return Ok(None);
        };
        match ConnSettings::read(Some(blob)) {
            Ok(settings) => Ok(settings),
            Err(defect) => {
                log::warn!(
                    "settings: connection {} unreadable ({defect})",
                    slot.number()
                );
                Ok(None)
            }
        }
    }

    /// Stores the row's settings; `None` removes the blob only (not the secret: [`PlatformSettings::disconnect`] removes both). A value
    /// equal to the stored one is not written; settings that fail their limits are `Refused`.
    pub fn set_conn_settings(
        &mut self,
        slot: Slot,
        settings: Option<&ConnSettings>,
    ) -> Result<(), SettingsError> {
        let key = slot.settings_key();
        let Some(settings) = settings else {
            if self.open()?.remove(key).map_err(storage)? {
                self.writes += 1;
            }
            return Ok(());
        };
        let blob = settings.encode().map_err(|_| SettingsError::Refused)?;
        if self.conn_settings(slot)?.as_ref() == Some(settings) {
            return Ok(());
        }
        self.open()?.set_blob(key, &blob).map_err(storage)?;
        self.writes += 1;
        Ok(())
    }

    /// The row's secret (its app password or refresh token), `None` when none is stored. A Tasks row on the Calendar row's account
    /// reads `c1s`.
    pub fn conn_secret(&mut self, slot: Slot) -> Result<Option<ConnSecret>, SettingsError> {
        let owner = self.secret_owner(slot)?;
        self.read_conn_secret(owner.secret_key())
    }

    /// Stores the row's secret, replacing a stored one: the Tasks row on the Calendar row's account writes `c1s`, so a rotation never
    /// leaves two copies. A renewed refresh token is written once, at the end of the phase that got it.
    pub fn set_conn_secret(
        &mut self,
        slot: Slot,
        secret: &ConnSecret,
    ) -> Result<(), SettingsError> {
        let owner = self.secret_owner(slot)?;
        self.put_conn_secret(owner.secret_key(), Some(secret.expose().as_bytes()))
    }

    /// Removes the row's settings and its own secret. When the Tasks row signs in with the Calendar row's account, disconnecting the
    /// Calendar row first gives the Tasks row its own copy of the secret (and clears its `same_account`), so it stays connected;
    /// disconnecting the Tasks row never touches `c1s`. Revoking the token is the caller's request, made before this.
    pub fn disconnect(&mut self, slot: Slot) -> Result<(), SettingsError> {
        if slot == Slot::Cal {
            self.hand_over_shared_secret()?;
        }
        let owner = self.secret_owner(slot)?;
        if owner == slot {
            self.put_conn_secret(slot.secret_key(), None)?;
        }
        self.set_conn_settings(slot, None)
    }

    /// The user's Google and Microsoft client ids, Microsoft's tenant and whether Google's client secret is stored; a value that
    /// fails its check reads as not set.
    pub fn client_ids(&mut self) -> Result<ClientIds, SettingsError> {
        let google = self.client_id_text(Kind::Google)?;
        let microsoft = self.client_id_text(Kind::Microsoft)?;
        let mut ids = ClientIds::stored(google.as_deref(), microsoft.as_deref());
        if let Some(tenant) = self.str_text(ClientIds::TENANT_KEY, TENANT_MAX)? {
            let _ = ids.set_tenant(&tenant);
        }
        ids.set_google_secret(self.google_client_secret()?.is_some());
        Ok(ids)
    }

    /// Stores a provider's client app as the page saved it (`SettingsChange::ClientApp`, checked by `ClientIds::apply` again here):
    /// an empty `id` removes the id with Microsoft's tenant or Google's secret; else the id, Microsoft's tenant (empty removes it)
    /// and Google's secret, which is written only when given.
    pub fn set_client_app(
        &mut self,
        kind: Kind,
        id: &str,
        tenant: &str,
        secret: Option<&ConnSecret>,
    ) -> Result<(), SettingsError> {
        ClientIds::default()
            .apply(kind, id, tenant, secret.is_some())
            .map_err(|_| SettingsError::Refused)?;
        let id = Some(id).filter(|id| !id.is_empty());
        self.set_client_id(kind, id)?;
        match (kind, id) {
            (Kind::Microsoft, Some(_)) => self.set_str_text(ClientIds::TENANT_KEY, Some(tenant)),
            (Kind::Microsoft, None) => self.set_str_text(ClientIds::TENANT_KEY, None),
            (_, None) => self.set_google_client_secret(None),
            (_, Some(_)) => {
                secret.map_or(Ok(()), |secret| self.set_google_client_secret(Some(secret)))
            }
        }
    }

    /// Stores one provider's client id, or removes it for `None`. An id that fails its check (or CalDAV, which has none) is `Refused`.
    pub fn set_client_id(&mut self, kind: Kind, id: Option<&str>) -> Result<(), SettingsError> {
        let key = ClientIds::key(kind).ok_or(SettingsError::Refused)?;
        let Some(id) = id else {
            if self.open()?.remove(key).map_err(storage)? {
                self.writes += 1;
            }
            return Ok(());
        };
        ClientIds::default()
            .set(kind, id)
            .map_err(|_| SettingsError::Refused)?;
        if self.client_id_text(kind)?.as_deref() == Some(id) {
            return Ok(());
        }
        self.open()?.set_str(key, id).map_err(storage)?;
        self.writes += 1;
        Ok(())
    }

    /// Google's client secret when the provider needs one, `None` when none is stored.
    pub fn google_client_secret(&mut self) -> Result<Option<ConnSecret>, SettingsError> {
        self.read_conn_secret(KEY_GOOGLE_SECRET)
    }

    /// Stores Google's client secret, or removes it for `None`.
    pub fn set_google_client_secret(
        &mut self,
        secret: Option<&ConnSecret>,
    ) -> Result<(), SettingsError> {
        self.put_conn_secret(KEY_GOOGLE_SECRET, secret.map(|s| s.expose().as_bytes()))
    }

    /// The row whose key holds this row's secret.
    fn secret_owner(&mut self, slot: Slot) -> Result<Slot, SettingsError> {
        let same_account = slot == Slot::Task
            && self
                .conn_settings(slot)?
                .is_some_and(|settings| settings.same_account);
        Ok(slot.secret_owner(same_account))
    }

    fn hand_over_shared_secret(&mut self) -> Result<(), SettingsError> {
        let Some(mut tasks) = self.conn_settings(Slot::Task)? else {
            return Ok(());
        };
        if !tasks.same_account {
            return Ok(());
        }
        if let Some(secret) = self.read_conn_secret(Slot::Cal.secret_key())? {
            self.put_conn_secret(Slot::Task.secret_key(), Some(secret.expose().as_bytes()))?;
        }
        tasks.same_account = false;
        self.set_conn_settings(Slot::Task, Some(&tasks))
    }

    /// A secret text in a zeroed buffer; an absent key, an empty or over-long value, or one that fails `Secret`'s check is `None`.
    fn read_conn_secret(&mut self, key: &str) -> Result<Option<ConnSecret>, SettingsError> {
        let bytes = self.read_secret_blob(key, |len| (1..=K_CONN_SECRET_MAX).contains(&len))?;
        Ok(bytes.and_then(|bytes| ConnSecret::from_vec(bytes).ok()))
    }

    fn put_conn_secret(&mut self, key: &str, bytes: Option<&[u8]>) -> Result<(), SettingsError> {
        self.put_secret_blob(key, bytes, K_CONN_SECRET_MAX)
    }

    fn client_id_text(&mut self, kind: Kind) -> Result<Option<String>, SettingsError> {
        match ClientIds::key(kind) {
            Some(key) => self.str_text(key, CLIENT_ID_MAX),
            None => Ok(None),
        }
    }

    /// A text of at most `max` bytes; an absent key or a longer value is `None`.
    fn str_text(&mut self, key: &str, max: usize) -> Result<Option<String>, SettingsError> {
        let nvs = self.open()?;
        let Some(len) = nvs.str_len(key).map_err(storage)? else {
            return Ok(None);
        };
        if len > max + 1 {
            return Ok(None);
        }
        let mut buf = vec![0u8; len];
        let text = nvs
            .get_str(key, &mut buf)
            .map_err(storage)?
            .map(str::to_owned);
        buf.wipe();
        Ok(text)
    }

    /// Writes a text, or removes the key for `None` or an empty text; an equal value is not written.
    fn set_str_text(&mut self, key: &str, text: Option<&str>) -> Result<(), SettingsError> {
        let text = text.filter(|text| !text.is_empty());
        let Some(text) = text else {
            if self.open()?.remove(key).map_err(storage)? {
                self.writes += 1;
            }
            return Ok(());
        };
        if self.str_text(key, text.len())?.as_deref() == Some(text) {
            return Ok(());
        }
        self.open()?.set_str(key, text).map_err(storage)?;
        self.writes += 1;
        Ok(())
    }
}
