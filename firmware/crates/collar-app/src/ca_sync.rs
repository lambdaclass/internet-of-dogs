//! Keeps the modem's CA certificate in step with the one in flash.
//!
//! The console (or a `host-sim provision` image) stores the backend's CA
//! certificate in the `config` partition; the SIM7080G verifies TLS against
//! its own copy in `/customer/`. Before a provisioned wake uses the radio,
//! [`sync_ca_cert_to_modem`] compares the stored certificate (name and
//! SHA-256) with the `CaSyncState` record of the last successful upload and,
//! only if they differ, uploads it through `ModemSession::provision_ca_cert`
//! and records the new state. Steady-state wakes therefore cost one small
//! flash read and no AT traffic.

use core::fmt;

use embedded_storage_async::nor_flash::NorFlash;
use sim7080g::{ModemControl, ModemSession, SessionError, Transport};
use storage::{
    CaCertMeta, CaSyncState, CaSyncStatus, ConfigStore, MAX_STORED_CA_PEM_BYTES, StorageError,
};

/// What [`sync_ca_cert_to_modem`] did.
///
/// Every outcome lets the wake carry on: at worst the modem keeps the
/// certificate it had, and the next wake tries again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaSync {
    /// Uploaded to the modem and recorded.
    Synced(CaCertMeta),
    /// Uploaded, but the record could not be saved: the next wake uploads
    /// it again (harmless).
    SyncedNotRecorded(CaCertMeta, StorageError),
    /// The modem already holds this certificate: nothing sent.
    AlreadySynced(CaCertMeta),
    /// No certificate in flash: the modem's copy (installed out of band, as
    /// before M5) is used as is.
    MissingInFlash,
    /// The certificate in flash has another name than the endpoint's.
    OtherName(CaCertMeta),
    /// The certificate could not be read (a damaged chunk fails its SHA-256
    /// check): nothing sent.
    Storage(StorageError),
    /// The upload failed; the session has recovered or parked the modem.
    Modem(CaCertMeta, SessionError),
}

impl fmt::Display for CaSync {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Synced(meta) => write!(f, "{meta}: synced to the modem"),
            Self::SyncedNotRecorded(meta, error) => write!(
                f,
                "{meta}: synced to the modem, but not recorded ({error}); the next wake \
                 uploads it again"
            ),
            Self::AlreadySynced(meta) => write!(f, "{meta}: already synced"),
            Self::MissingInFlash => {
                f.write_str("missing in flash; relying on the modem's own copy")
            }
            Self::OtherName(meta) => write!(
                f,
                "flash holds `{}`, the endpoint expects another name: not synced",
                meta.name()
            ),
            Self::Storage(error) => write!(f, "unreadable in flash ({error}): not synced"),
            Self::Modem(meta, error) => write!(f, "{meta}: upload failed ({error})"),
        }
    }
}

/// Uploads the stored CA certificate named `name` to the modem if the modem
/// does not hold this version yet, then records it.
///
/// The 3 KiB reassembly buffer is a local of this (never inlined) future,
/// so it exists only while a sync runs and is not part of every caller's
/// state.
#[inline(never)]
pub async fn sync_ca_cert_to_modem<T, C, F>(
    session: &ModemSession<'_, T, C>,
    store: &mut ConfigStore<F>,
    name: &str,
) -> CaSync
where
    T: Transport,
    C: ModemControl,
    F: NorFlash,
{
    match store.ca_sync_status(name).await {
        Ok(CaSyncStatus::NeedsSync(_)) => {}
        Ok(CaSyncStatus::Synced(meta)) => return CaSync::AlreadySynced(meta),
        Ok(CaSyncStatus::NotStored) => return CaSync::MissingInFlash,
        Ok(CaSyncStatus::OtherName(meta)) => return CaSync::OtherName(meta),
        Err(error) => return CaSync::Storage(error),
    }
    let mut pem = [0_u8; MAX_STORED_CA_PEM_BYTES];
    let (meta, len) = match store.load_ca_cert(&mut pem).await {
        Ok(Some(found)) => found,
        Ok(None) => return CaSync::MissingInFlash,
        Err(error) => return CaSync::Storage(error),
    };
    let Some(pem) = pem.get(..len) else {
        return CaSync::Storage(StorageError::Internal);
    };
    if let Err(error) = session.provision_ca_cert(meta.name(), pem).await {
        return CaSync::Modem(meta, error);
    }
    match store.save_ca_sync(&CaSyncState::from_meta(&meta)).await {
        Ok(()) => CaSync::Synced(meta),
        Err(error) => CaSync::SyncedNotRecorded(meta, error),
    }
}
