//! Durable device configuration, provisioning and CA certificate over NOR
//! flash.

use core::ops::Range;

use embedded_storage_async::nor_flash::{MultiwriteNorFlash, NorFlash};
use sequential_storage::cache::{Cache, Uncached};
use sequential_storage::map::{MapConfig, MapStorage};
use tracker_core::DeviceConfig;

use crate::ca_cert::{
    CA_CHUNK_BYTES, CA_CHUNK_RECORD_MAX_LEN, CA_META_RECORD_MAX_LEN, CA_SYNC_RECORD_MAX_LEN,
    CaCertMeta, CaSyncState, MAX_CA_CHUNKS, MAX_STORED_CA_PEM_BYTES, decode_ca_chunk,
    decode_ca_meta, decode_ca_sync, encode_ca_chunk, encode_ca_meta, encode_ca_sync,
};
use crate::codec::{CONFIG_RECORD_LEN, decode_config, encode_config};
use crate::provisioning::{
    PROVISIONING_RECORD_MAX_LEN, ProvisioningData, decode_provisioning, encode_provisioning,
};
use crate::sha256::Sha256;
use crate::{AlignedBuf, MAX_RECORD_LEN, StorageError, check_region, needs_format};

/// Map keys of the `config` partition. Keys this firmware does not know are
/// ignored (and kept by garbage collection), so an older firmware after an
/// OTA rollback still finds its configuration.
pub mod keys {
    /// [`tracker_core::DeviceConfig`] (`RecordKind::Config`).
    pub const CONFIG: u8 = 1;
    /// [`crate::ProvisioningData`] (`RecordKind::Provisioning`).
    pub const PROVISIONING: u8 = 2;
    /// [`crate::CaCertMeta`] (`RecordKind::CaCertMeta`), the commit record
    /// of the CA certificate.
    pub const CA_META: u8 = 3;
    /// [`crate::CaSyncState`] (`RecordKind::CaSync`).
    pub const CA_SYNC: u8 = 4;
    /// First CA certificate chunk (`RecordKind::CaCertChunk`); chunk `i` is
    /// key `CA_CHUNK_BASE + i`, up to `CA_CHUNK_BASE + MAX_CA_CHUNKS - 1`.
    pub const CA_CHUNK_BASE: u8 = 16;
}

const _: () = assert!(keys::CA_CHUNK_BASE as usize + MAX_CA_CHUNKS <= u8::MAX as usize);

type ConfigCache = Cache<Uncached, Uncached, Uncached, u8>;

/// Where the CA certificate an endpoint expects stands, see
/// [`ConfigStore::ca_sync_status`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaSyncStatus {
    /// No certificate is stored in flash.
    NotStored,
    /// The stored certificate has another file name than the one expected.
    OtherName(CaCertMeta),
    /// The modem already holds this certificate (name and SHA-256 match the
    /// last successful provisioning).
    Synced(CaCertMeta),
    /// The certificate is stored but the modem does not hold this version
    /// yet: provision it, then [`ConfigStore::save_ca_sync`].
    NeedsSync(CaCertMeta),
}

/// Small records rescued across a format (see [`ConfigStore::save`]).
#[derive(Clone, Copy)]
struct Salvage {
    config: Option<DeviceConfig>,
    provisioning: Option<ProvisioningData>,
    sync: Option<CaSyncState>,
}

/// The `config` partition: [`DeviceConfig`], [`ProvisioningData`] and the
/// CA certificate on a NOR flash region.
///
/// Built on [`sequential_storage::map`], one map key per record (see
/// [`keys`]): saving appends a new CRC-protected record and old ones are
/// garbage-collected page by page, so the region wears evenly and a power
/// cut during a save leaves either the previous record or the new one, never
/// a mix. Records are re-validated when loaded.
///
/// The CA certificate spans several records; [`Self::save_ca_cert`] commits
/// them in an order that leaves, after any power cut, the previous
/// certificate, no certificate, or the new one (never a mixed one that
/// loads).
pub struct ConfigStore<F: NorFlash> {
    storage: MapStorage<u8, F, ConfigCache>,
    buf: AlignedBuf<MAX_RECORD_LEN>,
    formats: u32,
}

impl<F: NorFlash> ConfigStore<F> {
    /// Opens the store in `range` of `flash`. Nothing is written.
    ///
    /// # Errors
    ///
    /// [`StorageError::InvalidRegion`] unless `range` is aligned to erase
    /// pages, spans at least two of them, and lies within the device.
    pub fn new(flash: F, range: Range<u32>) -> Result<Self, StorageError> {
        check_region(&flash, &range)?;
        let config = MapConfig::try_new(range).map_err(|_| StorageError::InvalidRegion)?;
        Ok(Self {
            storage: MapStorage::new(flash, config, Cache::new_uncached()),
            buf: AlignedBuf::new(),
            formats: 0,
        })
    }

    /// Times a write had to erase an unrepairable region.
    #[must_use]
    pub const fn formats(&self) -> u32 {
        self.formats
    }

    /// Closes the store and returns the flash.
    #[must_use]
    pub fn into_flash(self) -> F {
        self.storage.destroy().0
    }

    /// Loads the most recently saved configuration; `Ok(None)` if none was
    /// ever saved.
    ///
    /// # Errors
    ///
    /// The flash driver error, [`StorageError::Corrupted`], or a codec error
    /// if the stored record does not decode or validate. Callers fall back to
    /// [`DeviceConfig::DEFAULT`]; the next [`Self::save`] repairs the store.
    pub async fn load(&mut self) -> Result<Option<DeviceConfig>, StorageError> {
        self.fetch(keys::CONFIG, decode_config).await
    }

    /// Persists `config`. It is validated first; an invalid configuration is
    /// never written.
    ///
    /// If the region is corrupted beyond `sequential-storage`'s repair (or
    /// holds a record too large to migrate), it is erased and the write
    /// retried once: the configuration being saved supersedes whatever was
    /// there. Before the erase, the [`ProvisioningData`] and the
    /// [`CaSyncState`] are read back if they still decode, and rewritten
    /// afterwards, so a damaged configuration record never silently wipes
    /// the collar's credentials. (The CA certificate itself is not carried
    /// over; the modem keeps its copy.) Every such erase counts in
    /// [`Self::formats`].
    ///
    /// # Errors
    ///
    /// [`StorageError::InvalidConfig`] or the flash driver error.
    pub async fn save(&mut self, config: &DeviceConfig) -> Result<(), StorageError> {
        let mut record = [0_u8; CONFIG_RECORD_LEN];
        let len = encode_config(config, &mut record)?;
        let record = record.get(..len).ok_or(StorageError::Internal)?;
        self.store_record(keys::CONFIG, record).await
    }

    /// Loads the provisioning record; `Ok(None)` if the collar was never
    /// provisioned at runtime.
    ///
    /// # Errors
    ///
    /// The flash driver error, [`StorageError::Corrupted`], or a codec error
    /// ([`StorageError::InvalidProvisioning`] included) if the record does
    /// not decode or validate.
    pub async fn load_provisioning(&mut self) -> Result<Option<ProvisioningData>, StorageError> {
        self.fetch(keys::PROVISIONING, decode_provisioning).await
    }

    /// Persists the provisioning record (validated by construction). Format
    /// recovery as in [`Self::save`], carrying the configuration and the
    /// sync record over.
    ///
    /// # Errors
    ///
    /// The flash driver error.
    pub async fn save_provisioning(&mut self, data: &ProvisioningData) -> Result<(), StorageError> {
        let mut record = [0_u8; PROVISIONING_RECORD_MAX_LEN];
        let len = encode_provisioning(data, &mut record)?;
        let record = record.get(..len).ok_or(StorageError::Internal)?;
        self.store_record(keys::PROVISIONING, record).await
    }

    /// Loads the metadata of the stored CA certificate; `Ok(None)` if none
    /// is committed.
    ///
    /// # Errors
    ///
    /// The flash driver error, [`StorageError::Corrupted`], or a codec error.
    pub async fn load_ca_cert_meta(&mut self) -> Result<Option<CaCertMeta>, StorageError> {
        self.fetch(keys::CA_META, decode_ca_meta).await
    }

    /// Loads the stored CA certificate into `out`: its metadata and length
    /// (`out[..len]` is the PEM); `Ok(None)` if none is committed.
    ///
    /// # Errors
    ///
    /// [`StorageError::Corrupted`] if a chunk is missing, has the wrong index
    /// or length, or the SHA-256 of the reassembled certificate does not
    /// match its metadata; otherwise the flash driver or codec error.
    pub async fn load_ca_cert(
        &mut self,
        out: &mut [u8; MAX_STORED_CA_PEM_BYTES],
    ) -> Result<Option<(CaCertMeta, usize)>, StorageError> {
        let Some(meta) = self.load_ca_cert_meta().await? else {
            return Ok(None);
        };
        self.read_ca_chunks(&meta, Some(out)).await?;
        Ok(Some((meta, meta.total_len())))
    }

    /// Loads the record of the certificate last provisioned into the modem.
    ///
    /// # Errors
    ///
    /// The flash driver error, [`StorageError::Corrupted`], or a codec error.
    pub async fn load_ca_sync(&mut self) -> Result<Option<CaSyncState>, StorageError> {
        self.fetch(keys::CA_SYNC, decode_ca_sync).await
    }

    /// Records that the modem now holds `sync`'s certificate.
    ///
    /// # Errors
    ///
    /// The flash driver error.
    pub async fn save_ca_sync(&mut self, sync: &CaSyncState) -> Result<(), StorageError> {
        let mut record = [0_u8; CA_SYNC_RECORD_MAX_LEN];
        let len = encode_ca_sync(sync, &mut record)?;
        let record = record.get(..len).ok_or(StorageError::Internal)?;
        self.store_record(keys::CA_SYNC, record).await
    }

    /// Compares the stored certificate with the one an endpoint expects
    /// (`expected_name`) and with the last modem provisioning. A sync record
    /// that does not decode counts as "not synced" (re-provisioning is
    /// harmless).
    ///
    /// # Errors
    ///
    /// The error of [`Self::load_ca_cert_meta`].
    pub async fn ca_sync_status(
        &mut self,
        expected_name: &str,
    ) -> Result<CaSyncStatus, StorageError> {
        let Some(meta) = self.load_ca_cert_meta().await? else {
            return Ok(CaSyncStatus::NotStored);
        };
        if meta.name() != expected_name {
            return Ok(CaSyncStatus::OtherName(meta));
        }
        let synced = matches!(self.load_ca_sync().await, Ok(Some(sync)) if sync.matches(&meta));
        Ok(if synced {
            CaSyncStatus::Synced(meta)
        } else {
            CaSyncStatus::NeedsSync(meta)
        })
    }

    /// `Some(meta)` if a certificate named `expected_name` is stored and the
    /// modem does not hold this version of it yet
    /// ([`CaSyncStatus::NeedsSync`]); `None` otherwise.
    ///
    /// # Errors
    ///
    /// The error of [`Self::load_ca_cert_meta`].
    pub async fn ca_needs_modem_sync(
        &mut self,
        expected_name: &str,
    ) -> Result<Option<CaCertMeta>, StorageError> {
        Ok(match self.ca_sync_status(expected_name).await? {
            CaSyncStatus::NeedsSync(meta) => Some(meta),
            _ => None,
        })
    }

    /// Erases the whole region: configuration, provisioning, CA certificate
    /// and sync record. Not counted in [`Self::formats`].
    ///
    /// # Errors
    ///
    /// The flash driver error.
    pub async fn wipe_all(&mut self) -> Result<(), StorageError> {
        self.storage.erase_all().await.map_err(StorageError::from)
    }

    /// Fetches `key` and decodes it with `decode`.
    async fn fetch<T>(
        &mut self,
        key: u8,
        decode: impl FnOnce(&[u8]) -> Result<T, StorageError>,
    ) -> Result<Option<T>, StorageError> {
        let record = self
            .storage
            .fetch_item::<&[u8]>(&mut self.buf.0, &key)
            .await?;
        record.map(decode).transpose()
    }

    /// Reads every chunk of `meta`, checking index, length and the overall
    /// SHA-256; copies the PEM into `out` if given.
    async fn read_ca_chunks(
        &mut self,
        meta: &CaCertMeta,
        mut out: Option<&mut [u8; MAX_STORED_CA_PEM_BYTES]>,
    ) -> Result<(), StorageError> {
        let mut hasher = Sha256::new();
        for index in 0..meta.chunk_count() {
            let expected_len = meta.chunk_len(index);
            let start = usize::from(index) * CA_CHUNK_BYTES;
            let key = keys::CA_CHUNK_BASE.saturating_add(index);
            let record = self
                .storage
                .fetch_item::<&[u8]>(&mut self.buf.0, &key)
                .await?
                .ok_or(StorageError::Corrupted)?;
            let (found, data) = decode_ca_chunk(record).map_err(|_| StorageError::Corrupted)?;
            if found != index || data.len() != expected_len {
                return Err(StorageError::Corrupted);
            }
            hasher.update(data);
            if let Some(out) = out.as_deref_mut() {
                out.get_mut(start..start + expected_len)
                    .ok_or(StorageError::Corrupted)?
                    .copy_from_slice(data);
            }
        }
        if hasher.finalize() == *meta.sha256() {
            Ok(())
        } else {
            Err(StorageError::Corrupted)
        }
    }

    /// Writes the chunks of `pem`, reads them back and commits them with
    /// `meta`. [`StorageError::Corrupted`], with nothing committed, if a
    /// format on the way erased some of them.
    async fn write_ca_cert(&mut self, meta: &CaCertMeta, pem: &[u8]) -> Result<(), StorageError> {
        let mut record = [0_u8; CA_CHUNK_RECORD_MAX_LEN];
        for (index, chunk) in (0..meta.chunk_count()).zip(pem.chunks(CA_CHUNK_BYTES)) {
            let len = encode_ca_chunk(index, chunk, &mut record)?;
            let bytes = record.get(..len).ok_or(StorageError::Internal)?;
            self.store_record(keys::CA_CHUNK_BASE.saturating_add(index), bytes)
                .await?;
        }
        self.read_ca_chunks(meta, None).await?;

        let mut record = [0_u8; CA_META_RECORD_MAX_LEN];
        let len = encode_ca_meta(meta, &mut record)?;
        let bytes = record.get(..len).ok_or(StorageError::Internal)?;
        // Not `store_record`: after a format it would commit metadata whose
        // chunks are gone.
        match self
            .storage
            .store_item(&mut self.buf.0, &keys::CA_META, &bytes)
            .await
        {
            Err(error) if needs_format(&error) => {
                self.reformat(keys::CA_META).await?;
                Err(StorageError::Corrupted)
            }
            result => result.map_err(StorageError::from),
        }
    }

    /// Stores `record` under `key`, formatting the region (and carrying the
    /// other small records over) if it is beyond repair.
    async fn store_record(&mut self, key: u8, record: &[u8]) -> Result<(), StorageError> {
        match self
            .storage
            .store_item(&mut self.buf.0, &key, &record)
            .await
        {
            Err(error) if needs_format(&error) => {
                let salvage = self.salvage(key).await;
                self.format().await?;
                self.storage
                    .store_item(&mut self.buf.0, &key, &record)
                    .await?;
                self.restore(&salvage).await
            }
            result => result.map_err(StorageError::from),
        }
    }

    /// Erases the region after unrepairable corruption.
    async fn format(&mut self) -> Result<(), StorageError> {
        self.formats = self.formats.saturating_add(1);
        self.storage.erase_all().await.map_err(StorageError::from)
    }

    /// Erases the region and carries the small records over, except `except`.
    async fn reformat(&mut self, except: u8) -> Result<(), StorageError> {
        let salvage = self.salvage(except).await;
        self.format().await?;
        self.restore(&salvage).await
    }

    /// Reads back the small records that still decode, except `except`.
    async fn salvage(&mut self, except: u8) -> Salvage {
        Salvage {
            config: if except == keys::CONFIG {
                None
            } else {
                self.load().await.ok().flatten()
            },
            provisioning: if except == keys::PROVISIONING {
                None
            } else {
                self.load_provisioning().await.ok().flatten()
            },
            sync: if except == keys::CA_SYNC {
                None
            } else {
                self.load_ca_sync().await.ok().flatten()
            },
        }
    }

    /// Rewrites salvaged records into the freshly erased region.
    async fn restore(&mut self, salvage: &Salvage) -> Result<(), StorageError> {
        let mut record = [0_u8; PROVISIONING_RECORD_MAX_LEN];
        if let Some(config) = &salvage.config {
            let len = encode_config(config, &mut record)?;
            let bytes = record.get(..len).ok_or(StorageError::Internal)?;
            self.storage
                .store_item(&mut self.buf.0, &keys::CONFIG, &bytes)
                .await?;
        }
        if let Some(data) = &salvage.provisioning {
            let len = encode_provisioning(data, &mut record)?;
            let bytes = record.get(..len).ok_or(StorageError::Internal)?;
            self.storage
                .store_item(&mut self.buf.0, &keys::PROVISIONING, &bytes)
                .await?;
        }
        if let Some(sync) = &salvage.sync {
            let len = encode_ca_sync(sync, &mut record)?;
            let bytes = record.get(..len).ok_or(StorageError::Internal)?;
            self.storage
                .store_item(&mut self.buf.0, &keys::CA_SYNC, &bytes)
                .await?;
        }
        Ok(())
    }
}

impl<F: MultiwriteNorFlash> ConfigStore<F> {
    /// Stores a CA certificate: validates `name` and `pem`, then
    ///
    /// 1. if exactly this certificate is already committed and intact,
    ///    returns without writing;
    /// 2. removes the current [`CaCertMeta`] (un-commits the old certificate);
    /// 3. writes the chunks `0..chunk_count` and reads them back;
    /// 4. writes the new [`CaCertMeta`] (the commit);
    /// 5. removes a [`CaSyncState`] that does not match the new certificate,
    ///    so the next wake provisions the modem (belt and braces: the sync
    ///    check compares hashes anyway), and the chunks a longer previous
    ///    certificate left behind (best effort).
    ///
    /// A power cut leaves the previous certificate (before step 2), no
    /// certificate (steps 2 to 4), or the new one; [`Self::load_ca_cert`]
    /// never returns a mixed one.
    ///
    /// If a write has to format the region (see [`Self::save`]), the chunks
    /// written before it are lost: steps 3 and 4 then run once more.
    ///
    /// # Errors
    ///
    /// [`StorageError::InvalidCaCert`] before anything is written,
    /// [`StorageError::Corrupted`] if the chunks do not read back after the
    /// second attempt either (no certificate is committed then), or the
    /// flash driver error.
    pub async fn save_ca_cert(
        &mut self,
        name: &str,
        pem: &[u8],
    ) -> Result<CaCertMeta, StorageError> {
        let meta = CaCertMeta::for_pem(name, pem).map_err(StorageError::InvalidCaCert)?;
        let previous = self.load_ca_cert_meta().await.ok().flatten();
        if previous == Some(meta) && self.read_ca_chunks(&meta, None).await.is_ok() {
            return Ok(meta);
        }

        self.remove_record(keys::CA_META).await?;
        let mut written = self.write_ca_cert(&meta, pem).await;
        if written == Err(StorageError::Corrupted) {
            // A format took some chunks with it. It also left a clean region,
            // so a second pass is enough.
            written = self.write_ca_cert(&meta, pem).await;
        }
        written?;

        if let Ok(Some(sync)) = self.load_ca_sync().await
            && !sync.matches(&meta)
        {
            self.remove_record(keys::CA_SYNC).await?;
        }
        if let Some(previous) = previous {
            for index in meta.chunk_count()..previous.chunk_count() {
                // Unreferenced once the new metadata is committed; a failure
                // only wastes a few hundred bytes until the next save.
                let _ = self
                    .remove_record(keys::CA_CHUNK_BASE.saturating_add(index))
                    .await;
            }
        }
        Ok(meta)
    }

    /// Removes the provisioning record (the collar falls back to build-time
    /// credentials, or bench mode).
    ///
    /// # Errors
    ///
    /// The flash driver error.
    pub async fn clear_provisioning(&mut self) -> Result<(), StorageError> {
        self.remove_record(keys::PROVISIONING).await
    }

    /// Removes the stored CA certificate: its metadata first (so a power cut
    /// leaves no half-removed certificate that loads), then every chunk. The
    /// [`CaSyncState`] is kept: it describes the modem, which still holds
    /// the file.
    ///
    /// # Errors
    ///
    /// The flash driver error.
    pub async fn clear_ca_cert(&mut self) -> Result<(), StorageError> {
        self.remove_record(keys::CA_META).await?;
        for index in 0..MAX_CA_CHUNKS {
            let index = u8::try_from(index).unwrap_or(u8::MAX);
            self.remove_record(keys::CA_CHUNK_BASE.saturating_add(index))
                .await?;
        }
        Ok(())
    }

    /// Forgets which certificate the modem holds, so the next wake
    /// provisions it again.
    ///
    /// # Errors
    ///
    /// The flash driver error.
    pub async fn clear_ca_sync(&mut self) -> Result<(), StorageError> {
        self.remove_record(keys::CA_SYNC).await
    }

    /// Removes `key`, formatting (and carrying the other small records over)
    /// if the region is beyond repair.
    async fn remove_record(&mut self, key: u8) -> Result<(), StorageError> {
        match self.storage.remove_item(&mut self.buf.0, &key).await {
            Err(error) if needs_format(&error) => self.reformat(key).await,
            result => result.map_err(StorageError::from),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use embassy_futures::block_on;
    use tracker_core::TrackingMode;

    use super::*;
    use crate::sim_flash::{SECTOR_SIZE, SimNorFlash};

    const SIZE: usize = 2 * SECTOR_SIZE;
    type Flash = SimNorFlash<SIZE>;
    const RANGE: Range<u32> = 0..SIZE as u32;

    /// The real partition: 64 KiB.
    const PARTITION: usize = 16 * SECTOR_SIZE;
    type Partition = SimNorFlash<PARTITION>;
    const PARTITION_RANGE: Range<u32> = 0..PARTITION as u32;

    type FourPages = SimNorFlash<{ 4 * SECTOR_SIZE }>;
    const FOUR_PAGES: Range<u32> = 0..(4 * SECTOR_SIZE) as u32;

    const TOKEN: &str = "ptk_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn config(version: u32) -> DeviceConfig {
        DeviceConfig {
            config_version: version,
            tracking_mode: if version.is_multiple_of(2) {
                TrackingMode::Normal
            } else {
                TrackingMode::Eco
            },
            ..DeviceConfig::DEFAULT
        }
    }

    fn provisioning(apn: &str) -> ProvisioningData {
        ProvisioningData::new([0x42; 16], TOKEN, "https://api.example", apn, "ca.pem").unwrap()
    }

    fn pem(len: usize, fill: u8) -> Vec<u8> {
        let mut pem = Vec::from(&b"-----BEGIN CERTIFICATE-----\n"[..]);
        let end = b"\n-----END CERTIFICATE-----\n";
        while pem.len() + end.len() < len {
            pem.push(if pem.len() % 65 == 64 { b'\n' } else { fill });
        }
        pem.extend_from_slice(end);
        pem
    }

    #[test]
    fn empty_store_loads_nothing() {
        let mut store = ConfigStore::new(Flash::new(), RANGE).unwrap();
        assert_eq!(block_on(store.load()), Ok(None));
        assert_eq!(block_on(store.load_provisioning()), Ok(None));
        assert_eq!(block_on(store.load_ca_cert_meta()), Ok(None));
        assert_eq!(block_on(store.load_ca_sync()), Ok(None));
        let mut out = [0; MAX_STORED_CA_PEM_BYTES];
        assert_eq!(block_on(store.load_ca_cert(&mut out)), Ok(None));
        assert_eq!(
            block_on(store.ca_sync_status("ca.pem")),
            Ok(CaSyncStatus::NotStored)
        );
        assert!(matches!(
            ConfigStore::new(Flash::new(), 0..SECTOR_SIZE as u32),
            Err(StorageError::InvalidRegion)
        ));
    }

    #[test]
    fn latest_save_wins_across_reopen_and_garbage_collection() {
        let mut store = ConfigStore::new(Flash::new(), RANGE).unwrap();
        block_on(async {
            // Two 4 KiB pages hold ~68 records each: 500 saves wrap them many times.
            for version in 1..=500 {
                store.save(&config(version)).await.unwrap();
                assert_eq!(store.load().await.unwrap(), Some(config(version)));
            }
        });
        let flash = store.into_flash();
        assert_eq!(flash.stats().zero_to_one_bits, 0);
        assert!(flash.stats().erases > 5, "garbage collection must have run");
        let mut reopened = ConfigStore::new(flash, RANGE).unwrap();
        assert_eq!(block_on(reopened.load()), Ok(Some(config(500))));
    }

    #[test]
    fn invalid_configs_are_rejected_before_touching_flash() {
        let mut store = ConfigStore::new(Flash::new(), RANGE).unwrap();
        let mut invalid = DeviceConfig::DEFAULT;
        invalid.max_batches_per_wake = 0;
        assert!(matches!(
            block_on(store.save(&invalid)),
            Err(StorageError::InvalidConfig(_))
        ));
        assert!(matches!(
            block_on(store.save_ca_cert("ca.pem", b"not a certificate")),
            Err(StorageError::InvalidCaCert(_))
        ));
        assert!(matches!(
            block_on(store.save_ca_cert("../ca.pem", &pem(500, b'A'))),
            Err(StorageError::InvalidCaCert(_))
        ));
        let flash = store.into_flash();
        assert_eq!(flash.mutating_ops(), 0);
    }

    #[test]
    fn unrepairable_corruption_is_cleared_by_the_next_save() {
        let mut store = ConfigStore::new(Flash::new(), RANGE).unwrap();
        block_on(store.save(&config(1))).unwrap();
        let mut flash = store.into_flash();
        // Both pages marked closed: no page left to write into.
        for page in 0..2 {
            flash.image_mut()[page * SECTOR_SIZE..page * SECTOR_SIZE + 4].fill(0);
            flash.image_mut()[(page + 1) * SECTOR_SIZE - 4..(page + 1) * SECTOR_SIZE].fill(0);
        }
        let mut store = ConfigStore::new(flash, RANGE).unwrap();
        block_on(async {
            store.save(&config(2)).await.unwrap();
            assert_eq!(store.load().await.unwrap(), Some(config(2)));
        });
        assert_eq!(store.formats(), 1);
    }

    #[test]
    fn a_format_during_save_keeps_the_credentials_and_sync_record() {
        // A newer firmware (before an OTA rollback) left a record larger than
        // this firmware's scratch buffer in the oldest page. Reads of the
        // newer records still work, but garbage collection cannot migrate it:
        // the save formats, and must carry the credentials over.
        type Four = SimNorFlash<{ 4 * SECTOR_SIZE }>;
        const FOUR: Range<u32> = 0..(4 * SECTOR_SIZE) as u32;
        let mut raw = MapStorage::<u8, Four, ConfigCache>::new(
            Four::new(),
            MapConfig::try_new(FOUR).unwrap(),
            Cache::new_uncached(),
        );
        let mut big = AlignedBuf::<2048>::new();
        let foreign = [0x5A_u8; 1500];
        block_on(raw.store_item(&mut big.0, &99, &&foreign[..])).unwrap();
        let mut store = ConfigStore {
            storage: raw,
            buf: AlignedBuf::new(),
            formats: 0,
        };

        let cert = pem(600, b'B');
        let sync = block_on(async {
            // Fill the first page so that what follows lands in the second.
            for version in 1..=50 {
                store.save(&config(version)).await.unwrap();
            }
            store.save_provisioning(&provisioning("iot")).await.unwrap();
            // (`save_ca_cert` would already format here: removing the old
            // metadata scans every page, foreign record included.)
            let meta = CaCertMeta::for_pem("ca.pem", &cert).unwrap();
            let sync = CaSyncState::from_meta(&meta);
            store.save_ca_sync(&sync).await.unwrap();
            sync
        });
        assert_eq!(store.formats(), 0);

        let mut version = 100;
        while store.formats() == 0 && version < 600 {
            version += 1;
            block_on(store.save(&config(version))).unwrap();
        }
        assert_eq!(
            store.formats(),
            1,
            "garbage collection hit the foreign record"
        );
        block_on(async {
            assert_eq!(store.load().await.unwrap(), Some(config(version)));
            assert_eq!(
                store.load_provisioning().await.unwrap(),
                Some(provisioning("iot")),
                "credentials survive the format"
            );
            assert_eq!(store.load_ca_sync().await.unwrap(), Some(sync));
            assert_eq!(
                store.ca_sync_status("ca.pem").await.unwrap(),
                CaSyncStatus::NotStored
            );
            // The store keeps working, CA certificate included.
            let meta = store.save_ca_cert("ca.pem", &cert).await.unwrap();
            assert_eq!(
                store.ca_sync_status("ca.pem").await.unwrap(),
                CaSyncStatus::Synced(meta),
                "the modem already holds it"
            );
            store.save(&config(version + 1)).await.unwrap();
            assert_eq!(store.load().await.unwrap(), Some(config(version + 1)));
        });

        // Nothing decodes at all: a clean format, nothing restored.
        let mut flash = store.into_flash();
        for page in 0..4 {
            flash.image_mut()[page * SECTOR_SIZE..page * SECTOR_SIZE + 4].fill(0);
            flash.image_mut()[(page + 1) * SECTOR_SIZE - 4..(page + 1) * SECTOR_SIZE].fill(0);
        }
        let mut store = ConfigStore::new(flash, FOUR).unwrap();
        block_on(async {
            assert_eq!(
                store.load_provisioning().await,
                Err(StorageError::Corrupted)
            );
            store.save_provisioning(&provisioning("x")).await.unwrap();
            assert_eq!(store.formats(), 1);
            assert_eq!(store.load().await.unwrap(), None);
            assert_eq!(store.load_ca_sync().await.unwrap(), None);
            assert_eq!(
                store.load_provisioning().await.unwrap(),
                Some(provisioning("x"))
            );
        });
    }

    /// Four pages in which the next page turn has to format. Page 0 holds a
    /// provisioning record, page 1 lost its start marker to bit rot, page 2 is
    /// partly full and page 3 is free. The library repairs page 1 by erasing
    /// it, so the provisioning record behind it can no longer be found, and
    /// garbage collecting page 0 fails. Removing a record does not notice.
    fn a_page_turn_from_a_format(saves_in_page_2: u32) -> ConfigStore<FourPages> {
        let mut store = ConfigStore::new(FourPages::new(), FOUR_PAGES).unwrap();
        block_on(store.save_provisioning(&provisioning("iot"))).unwrap();
        let mut version = 0;
        // The first word of a page is its start marker.
        while store.storage.flash().image()[2 * SECTOR_SIZE] == 0xFF {
            version += 1;
            block_on(store.save(&config(version))).unwrap();
        }
        for _ in 0..saves_in_page_2 {
            version += 1;
            block_on(store.save(&config(version))).unwrap();
        }
        let mut flash = store.into_flash();
        flash.image_mut()[SECTOR_SIZE..SECTOR_SIZE + 4].fill(0xFF);
        ConfigStore::new(flash, FOUR_PAGES).unwrap()
    }

    #[test]
    fn a_format_during_save_ca_cert_never_commits_a_damaged_certificate() {
        let cert = pem(MAX_STORED_CA_PEM_BYTES, b'H');
        let mut formats = 0;
        // More saves move the page turn (and its format) to an earlier record
        // of the certificate: none at first, then the metadata, then chunk 7
        // down to chunk 1.
        for saves_in_page_2 in 0..60 {
            let mut store = a_page_turn_from_a_format(saves_in_page_2);
            let before = block_on(store.load()).unwrap();
            assert!(before.is_some());

            let meta = block_on(store.save_ca_cert("ca.pem", &cert)).unwrap();
            let mut out = [0; MAX_STORED_CA_PEM_BYTES];
            assert_eq!(
                block_on(store.load_ca_cert(&mut out)),
                Ok(Some((meta, cert.len()))),
                "{saves_in_page_2} saves in page 2, {} formats",
                store.formats()
            );
            assert_eq!(out[..], cert[..]);
            assert_eq!(block_on(store.load()), Ok(before));
            assert!(store.formats() <= 1);
            formats += store.formats();
        }
        assert!(formats >= 40, "only {formats} runs had to format");
    }

    #[test]
    fn records_coexist_in_the_partition() {
        let mut store = ConfigStore::new(Partition::new(), PARTITION_RANGE).unwrap();
        let cert = pem(MAX_STORED_CA_PEM_BYTES, b'C');
        assert_eq!(cert.len(), MAX_STORED_CA_PEM_BYTES);
        block_on(async {
            store.save(&config(3)).await.unwrap();
            store.save_provisioning(&provisioning("")).await.unwrap();
            let meta = store.save_ca_cert("root.pem", &cert).await.unwrap();
            assert_eq!(meta.chunk_count(), 8);

            let mut out = [0; MAX_STORED_CA_PEM_BYTES];
            let (loaded, len) = store.load_ca_cert(&mut out).await.unwrap().unwrap();
            assert_eq!(loaded, meta);
            assert_eq!(&out[..len], &cert[..]);
            assert_eq!(store.load().await.unwrap(), Some(config(3)));
            assert_eq!(
                store.load_provisioning().await.unwrap(),
                Some(provisioning(""))
            );
        });
        let flash = store.into_flash();
        assert_eq!(flash.stats().zero_to_one_bits, 0);
        let mut store = ConfigStore::new(flash, PARTITION_RANGE).unwrap();
        block_on(async {
            let mut out = [0; MAX_STORED_CA_PEM_BYTES];
            let (_, len) = store.load_ca_cert(&mut out).await.unwrap().unwrap();
            assert_eq!(&out[..len], &cert[..]);
        });
    }

    #[test]
    fn modem_sync_follows_the_certificate() {
        let mut store = ConfigStore::new(Partition::new(), PARTITION_RANGE).unwrap();
        block_on(async {
            assert_eq!(store.ca_needs_modem_sync("ca.pem").await, Ok(None));
            let first = store.save_ca_cert("ca.pem", &pem(900, b'D')).await.unwrap();
            assert_eq!(store.ca_needs_modem_sync("ca.pem").await, Ok(Some(first)));
            assert_eq!(
                store.ca_sync_status("other.pem").await,
                Ok(CaSyncStatus::OtherName(first))
            );
            assert_eq!(store.ca_needs_modem_sync("other.pem").await, Ok(None));

            store
                .save_ca_sync(&CaSyncState::from_meta(&first))
                .await
                .unwrap();
            assert_eq!(store.ca_needs_modem_sync("ca.pem").await, Ok(None));
            assert_eq!(
                store.ca_sync_status("ca.pem").await,
                Ok(CaSyncStatus::Synced(first))
            );

            // Saving the same certificate again writes nothing.
            let before = store.storage_ops();
            assert_eq!(
                store.save_ca_cert("ca.pem", &pem(900, b'D')).await,
                Ok(first)
            );
            assert_eq!(store.storage_ops(), before);
            assert_eq!(store.ca_needs_modem_sync("ca.pem").await, Ok(None));

            // A rotated certificate clears the sync record and needs a sync.
            let second = store.save_ca_cert("ca.pem", &pem(500, b'E')).await.unwrap();
            assert_ne!(second.sha256(), first.sha256());
            assert_eq!(store.load_ca_sync().await, Ok(None));
            assert_eq!(store.ca_needs_modem_sync("ca.pem").await, Ok(Some(second)));
            // The chunks of the longer first certificate are gone.
            for index in second.chunk_count()..first.chunk_count() {
                let key = keys::CA_CHUNK_BASE + index;
                assert_eq!(store.fetch(key, |bytes| Ok(bytes.len())).await, Ok(None));
            }

            // Clearing keeps the sync record (the modem still has the file).
            store
                .save_ca_sync(&CaSyncState::from_meta(&second))
                .await
                .unwrap();
            store.clear_ca_cert().await.unwrap();
            assert_eq!(store.load_ca_cert_meta().await, Ok(None));
            assert!(store.load_ca_sync().await.unwrap().is_some());
            store.clear_ca_sync().await.unwrap();
            assert_eq!(store.load_ca_sync().await, Ok(None));
        });
    }

    #[test]
    fn a_damaged_chunk_is_detected() {
        let mut store = ConfigStore::new(Partition::new(), PARTITION_RANGE).unwrap();
        let cert = pem(1500, b'F');
        block_on(store.save_ca_cert("ca.pem", &cert)).unwrap();
        block_on(store.remove_record(keys::CA_CHUNK_BASE + 2)).unwrap();
        let mut out = [0; MAX_STORED_CA_PEM_BYTES];
        assert_eq!(
            block_on(store.load_ca_cert(&mut out)),
            Err(StorageError::Corrupted),
            "missing chunk"
        );

        // A chunk with the right index but other bytes: the hash catches it.
        let mut record = [0; CA_CHUNK_RECORD_MAX_LEN];
        let len = encode_ca_chunk(2, &[b'Z'; CA_CHUNK_BYTES], &mut record).unwrap();
        block_on(store.store_record(keys::CA_CHUNK_BASE + 2, &record[..len])).unwrap();
        assert_eq!(
            block_on(store.load_ca_cert(&mut out)),
            Err(StorageError::Corrupted),
            "hash mismatch"
        );

        // Re-saving repairs it (the intact check fails, so it rewrites).
        let meta = block_on(store.save_ca_cert("ca.pem", &cert)).unwrap();
        assert_eq!(
            block_on(store.load_ca_cert(&mut out)),
            Ok(Some((meta, 1500)))
        );
    }

    #[test]
    fn clearing_and_wiping() {
        let mut store = ConfigStore::new(Partition::new(), PARTITION_RANGE).unwrap();
        block_on(async {
            store.save(&config(4)).await.unwrap();
            store.save_provisioning(&provisioning("a")).await.unwrap();
            store.clear_provisioning().await.unwrap();
            assert_eq!(store.load_provisioning().await, Ok(None));
            assert_eq!(store.load().await, Ok(Some(config(4))));

            store.save_provisioning(&provisioning("b")).await.unwrap();
            store.save_ca_cert("ca.pem", &pem(700, b'G')).await.unwrap();
            store.wipe_all().await.unwrap();
            assert_eq!(store.load().await, Ok(None));
            assert_eq!(store.load_provisioning().await, Ok(None));
            assert_eq!(store.load_ca_cert_meta().await, Ok(None));
            assert_eq!(store.formats(), 0, "a wipe is not a recovery format");
        });
    }

    impl<const N: usize> ConfigStore<SimNorFlash<N>> {
        /// Writes plus erases so far, without closing the store.
        fn storage_ops(&mut self) -> u32 {
            // `MapStorage` has no flash accessor; round-trip through destroy.
            let storage = core::mem::replace(
                &mut self.storage,
                MapStorage::new(
                    SimNorFlash::new(),
                    MapConfig::try_new(0..N as u32).unwrap(),
                    Cache::new_uncached(),
                ),
            );
            let (flash, cache) = storage.destroy();
            let ops = flash.mutating_ops();
            self.storage = MapStorage::new(flash, MapConfig::try_new(0..N as u32).unwrap(), cache);
            ops
        }
    }
}
