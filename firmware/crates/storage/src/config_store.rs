//! Durable device configuration over NOR flash.

use core::ops::Range;

use embedded_storage_async::nor_flash::NorFlash;
use sequential_storage::cache::{Cache, Uncached};
use sequential_storage::map::{MapConfig, MapStorage};
use tracker_core::DeviceConfig;

use crate::codec::{CONFIG_RECORD_LEN, decode_config, encode_config};
use crate::{AlignedBuf, MAX_RECORD_LEN, StorageError, check_region, needs_format};

/// Map key of the configuration record.
const CONFIG_KEY: u8 = 1;

type ConfigCache = Cache<Uncached, Uncached, Uncached, u8>;

/// The [`DeviceConfig`] on a NOR flash region.
///
/// Built on [`sequential_storage::map`]: saving appends a new CRC-protected
/// record and old ones are garbage-collected page by page, so the region
/// wears evenly and a power cut during [`Self::save`] leaves either the
/// previous configuration or the new one, never a mix. Records are
/// re-validated when loaded.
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

    /// Times [`Self::save`] had to erase an unrepairable region.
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
        let record = self
            .storage
            .fetch_item::<&[u8]>(&mut self.buf.0, &CONFIG_KEY)
            .await?;
        record.map(decode_config).transpose()
    }

    /// Persists `config`. It is validated first; an invalid configuration is
    /// never written.
    ///
    /// If the region is corrupted beyond `sequential-storage`'s repair (or
    /// holds a record too large to migrate), it is erased and the write
    /// retried once: the configuration being saved supersedes whatever was
    /// there.
    ///
    /// # Errors
    ///
    /// [`StorageError::InvalidConfig`] or the flash driver error.
    pub async fn save(&mut self, config: &DeviceConfig) -> Result<(), StorageError> {
        let mut record = [0_u8; CONFIG_RECORD_LEN];
        let len = encode_config(config, &mut record)?;
        let record = record.get(..len).ok_or(StorageError::Internal)?;
        match self
            .storage
            .store_item(&mut self.buf.0, &CONFIG_KEY, &record)
            .await
        {
            Err(error) if needs_format(&error) => {
                self.formats = self.formats.saturating_add(1);
                self.storage.erase_all().await?;
                self.storage
                    .store_item(&mut self.buf.0, &CONFIG_KEY, &record)
                    .await
                    .map_err(StorageError::from)
            }
            result => result.map_err(StorageError::from),
        }
    }
}

#[cfg(test)]
mod tests {
    use embassy_futures::block_on;
    use tracker_core::TrackingMode;

    use super::*;
    use crate::sim_flash::{SECTOR_SIZE, SimNorFlash};

    const SIZE: usize = 2 * SECTOR_SIZE;
    type Flash = SimNorFlash<SIZE>;
    const RANGE: Range<u32> = 0..SIZE as u32;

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

    #[test]
    fn empty_store_loads_nothing() {
        let mut store = ConfigStore::new(Flash::new(), RANGE).unwrap();
        assert_eq!(block_on(store.load()), Ok(None));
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
}
