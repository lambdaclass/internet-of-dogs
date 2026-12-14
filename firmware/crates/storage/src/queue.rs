//! Durable FIFO of telemetry fixes over NOR flash, with drop-oldest
//! eviction.

use core::ops::Range;

use embedded_storage_async::nor_flash::MultiwriteNorFlash;
use sequential_storage::cache::{Cache, Uncached};
use sequential_storage::queue::{QueueConfig, QueueStorage};
use tracker_core::TelemetryFix;
use tracker_core::ports::{QueuePushOutcome, TelemetryQueuePort};

use crate::codec::{decode_fix, encode_fix};
use crate::{AlignedBuf, MAX_RECORD_LEN, StorageError, check_region, needs_format};

type QueueCache = Cache<Uncached, Uncached, Uncached, ()>;

/// Counters describing how the queue protected itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct QueueStats {
    /// Oldest fixes discarded to make room for new ones.
    pub evicted: u32,
    /// Records skipped (and removed) because they did not decode as a valid
    /// fix: corrupted payloads behind a valid CRC, or records written by
    /// another firmware format.
    pub skipped_invalid: u32,
    /// Times the region had to be erased because `sequential-storage` could
    /// not repair it. Queued fixes are lost when this happens.
    pub formats: u32,
}

/// Durable FIFO of [`TelemetryFix`]es on a NOR flash region.
///
/// Built on [`sequential_storage::queue`]: every record is CRC-protected and
/// written append-only across erase pages, and an interrupted write or erase
/// is detected and repaired on the next access. A power cut during any
/// operation leaves either the state before it or the state after it (a
/// torn push is discarded; a torn pop either happened or did not).
///
/// When the region is full, [`Self::push`] evicts the oldest fixes one at a
/// time until the new fix fits, and reports exactly how many were dropped.
/// Records that do not decode are removed and counted instead of blocking
/// the queue; if the flash is corrupted beyond repair the region is erased
/// ([`QueueStats::formats`]) so the collar keeps working.
///
/// The storage cache is disabled (`Uncached`): every operation rediscovers
/// the page states from flash, so no RAM state can ever disagree with the
/// flash after a reset. Enabling a page cache is a measured optimisation
/// for later.
pub struct TelemetryQueue<F: MultiwriteNorFlash> {
    storage: QueueStorage<F, QueueCache>,
    buf: AlignedBuf<MAX_RECORD_LEN>,
    stats: QueueStats,
}

impl<F: MultiwriteNorFlash> TelemetryQueue<F> {
    /// Opens the queue stored in `range` of `flash`. Nothing is written; an
    /// erased region is an empty queue.
    ///
    /// # Errors
    ///
    /// [`StorageError::InvalidRegion`] unless `range` is aligned to erase
    /// pages, spans at least two of them, and lies within the device.
    pub fn new(flash: F, range: Range<u32>) -> Result<Self, StorageError> {
        check_region(&flash, &range)?;
        let config = QueueConfig::try_new(range).map_err(|_| StorageError::InvalidRegion)?;
        Ok(Self {
            storage: QueueStorage::new(flash, config, Cache::new_uncached()),
            buf: AlignedBuf::new(),
            stats: QueueStats::default(),
        })
    }

    /// Self-protection counters since [`Self::new`].
    #[must_use]
    pub const fn stats(&self) -> QueueStats {
        self.stats
    }

    /// Closes the queue and returns the flash.
    #[must_use]
    pub fn into_flash(self) -> F {
        self.storage.destroy().0
    }

    /// Upper bound of the evictions one push may need: every item of one
    /// page, at the smallest possible item size, plus slack for crossing
    /// into the next page.
    fn max_evictions_per_push() -> u32 {
        let overhead = usize::try_from(QueueStorage::<F, QueueCache>::item_overhead_size())
            .unwrap_or(usize::MAX);
        let smallest_item = overhead.saturating_add(F::WRITE_SIZE.max(1));
        let per_page = F::ERASE_SIZE.checked_div(smallest_item).unwrap_or(0);
        u32::try_from(per_page)
            .unwrap_or(u32::MAX)
            .saturating_add(2)
    }

    /// Erases the whole region after an unrepairable error.
    async fn format(&mut self) -> Result<(), StorageError> {
        self.stats.formats = self.stats.formats.saturating_add(1);
        self.storage.erase_all().await.map_err(StorageError::from)
    }

    /// Appends `fix`, evicting the oldest fixes if the region is full.
    ///
    /// # Errors
    ///
    /// The flash driver error, or a codec error (none for a valid fix).
    pub async fn push(&mut self, fix: &TelemetryFix) -> Result<QueuePushOutcome, StorageError> {
        let budget = Self::max_evictions_per_push();
        let mut evicted: u32 = 0;
        let mut formatted = false;
        loop {
            let len = encode_fix(fix, &mut self.buf.0)?;
            let record = self.buf.0.get(..len).ok_or(StorageError::Internal)?;
            let full = match self.storage.push(record, false).await {
                Ok(()) => {
                    self.stats.evicted = self.stats.evicted.saturating_add(evicted);
                    return Ok(if evicted == 0 {
                        QueuePushOutcome::Stored
                    } else {
                        QueuePushOutcome::StoredWithEviction { evicted }
                    });
                }
                Err(sequential_storage::Error::FullStorage) => true,
                Err(error) if needs_format(&error) && !formatted => {
                    formatted = true;
                    self.format().await?;
                    false
                }
                Err(error) => return Err(error.into()),
            };
            if !full {
                continue;
            }

            // Full: drop the oldest record and retry. Usually the oldest page
            // empties after a page's worth of pops, which frees it.
            let popped = if evicted < budget {
                self.storage.pop(&mut self.buf.0).await
            } else {
                Ok(None)
            };
            match popped {
                Ok(Some(_)) => evicted = evicted.saturating_add(1),
                Ok(None) => {
                    // Safety net, not expected to run: let `sequential-storage`
                    // erase the oldest page itself.
                    let len = encode_fix(fix, &mut self.buf.0)?;
                    let record = self.buf.0.get(..len).ok_or(StorageError::Internal)?;
                    self.storage.push(record, true).await?;
                    let evicted = evicted.saturating_add(1);
                    self.stats.evicted = self.stats.evicted.saturating_add(evicted);
                    return Ok(QueuePushOutcome::StoredWithEviction { evicted });
                }
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Copies up to `out.len()` of the oldest valid fixes into `out` without
    /// removing them; returns how many. Undecodable records met on the way
    /// are removed and counted in [`QueueStats::skipped_invalid`].
    ///
    /// # Errors
    ///
    /// The flash driver error.
    pub async fn peek_batch(&mut self, out: &mut [TelemetryFix]) -> Result<usize, StorageError> {
        match self.try_peek_batch(out).await {
            Err(error) if needs_format(&error) => {
                self.format().await?;
                Ok(0)
            }
            result => result.map_err(StorageError::from),
        }
    }

    async fn try_peek_batch(
        &mut self,
        out: &mut [TelemetryFix],
    ) -> Result<usize, sequential_storage::Error<F::Error>> {
        let mut filled = 0;
        if out.is_empty() {
            return Ok(0);
        }
        let mut iter = self.storage.iter().await?;
        while filled < out.len() {
            let Some(entry) = iter.next(&mut self.buf.0).await? else {
                break;
            };
            match decode_fix(&entry) {
                Ok(fix) => {
                    if let Some(slot) = out.get_mut(filled) {
                        *slot = fix;
                    }
                    filled += 1;
                }
                Err(_) => {
                    entry.pop().await?;
                    self.stats.skipped_invalid = self.stats.skipped_invalid.saturating_add(1);
                }
            }
        }
        Ok(filled)
    }

    /// Removes up to `count` of the oldest valid fixes; returns how many.
    /// Undecodable records are removed too but not counted towards `count`.
    ///
    /// # Errors
    ///
    /// The flash driver error; fixes removed before it stay removed.
    pub async fn pop_batch(&mut self, count: usize) -> Result<usize, StorageError> {
        let mut popped = 0;
        while popped < count {
            match self.storage.pop(&mut self.buf.0).await {
                Ok(Some(record)) => {
                    if decode_fix(record).is_ok() {
                        popped += 1;
                    } else {
                        self.stats.skipped_invalid = self.stats.skipped_invalid.saturating_add(1);
                    }
                }
                Ok(None) => break,
                Err(error) if needs_format(&error) => {
                    self.format().await?;
                    break;
                }
                Err(error) => return Err(error.into()),
            }
        }
        Ok(popped)
    }

    /// The oldest valid fix, without removing it.
    ///
    /// # Errors
    ///
    /// The flash driver error.
    pub async fn peek(&mut self) -> Result<Option<TelemetryFix>, StorageError> {
        let mut slot = [TelemetryFix::new(
            tracker_core::Coordinates::ORIGIN,
            tracker_core::UnixTime::from_secs(0),
        )];
        let count = self.peek_batch(&mut slot).await?;
        Ok(if count == 0 {
            None
        } else {
            slot.first().copied()
        })
    }

    /// Removes and returns the oldest valid fix.
    ///
    /// # Errors
    ///
    /// The flash driver error.
    pub async fn pop(&mut self) -> Result<Option<TelemetryFix>, StorageError> {
        let fix = self.peek().await?;
        if fix.is_some() {
            self.pop_batch(1).await?;
        }
        Ok(fix)
    }

    /// Number of valid fixes queued. Walks the whole region: meant for
    /// diagnostics and tests, not for the wake cycle.
    ///
    /// # Errors
    ///
    /// The flash driver error.
    pub async fn len(&mut self) -> Result<usize, StorageError> {
        let mut count = 0;
        let mut iter = self.storage.iter().await?;
        while let Some(entry) = iter.next(&mut self.buf.0).await? {
            if decode_fix(&entry).is_ok() {
                count += 1;
            }
        }
        Ok(count)
    }

    /// `true` if no valid fix is queued.
    ///
    /// # Errors
    ///
    /// The flash driver error.
    pub async fn is_empty(&mut self) -> Result<bool, StorageError> {
        Ok(self.peek().await?.is_none())
    }

    /// Erases the region, dropping every queued fix.
    ///
    /// # Errors
    ///
    /// The flash driver error.
    pub async fn clear(&mut self) -> Result<(), StorageError> {
        self.storage.erase_all().await.map_err(StorageError::from)
    }
}

impl<F: MultiwriteNorFlash> TelemetryQueuePort for TelemetryQueue<F> {
    type Error = StorageError;

    async fn push(&mut self, fix: &TelemetryFix) -> Result<QueuePushOutcome, StorageError> {
        Self::push(self, fix).await
    }

    async fn peek(&mut self) -> Result<Option<TelemetryFix>, StorageError> {
        Self::peek(self).await
    }

    async fn pop(&mut self) -> Result<Option<TelemetryFix>, StorageError> {
        Self::pop(self).await
    }

    async fn is_empty(&mut self) -> Result<bool, StorageError> {
        Self::is_empty(self).await
    }

    async fn peek_batch(&mut self, out: &mut [TelemetryFix]) -> Result<usize, StorageError> {
        Self::peek_batch(self, out).await
    }

    async fn pop_batch(&mut self, count: usize) -> Result<usize, StorageError> {
        Self::pop_batch(self, count).await
    }
}

#[cfg(test)]
mod tests {
    use embassy_futures::block_on;
    use tracker_core::{Coordinates, MicroDegrees, UnixTime};

    use super::*;
    use crate::sim_flash::{SECTOR_SIZE, SimNorFlash};
    use crate::{RecordKind, StoredRecordHeader};

    const SIZE: usize = 4 * SECTOR_SIZE;
    type Flash = SimNorFlash<SIZE>;
    const RANGE: Range<u32> = 0..SIZE as u32;

    fn fix(secs: u32) -> TelemetryFix {
        let lat = i32::try_from(secs % 1_000_000).unwrap();
        TelemetryFix::new(
            Coordinates::new(MicroDegrees::new(lat), MicroDegrees::new(-lat)).unwrap(),
            UnixTime::from_secs(secs),
        )
        .with_accuracy_m(3.5)
        .unwrap()
    }

    fn queue() -> TelemetryQueue<Flash> {
        TelemetryQueue::new(Flash::new(), RANGE).unwrap()
    }

    #[test]
    fn rejects_unusable_regions() {
        assert!(matches!(
            TelemetryQueue::new(Flash::new(), 0..SECTOR_SIZE as u32),
            Err(StorageError::InvalidRegion)
        ));
        assert!(matches!(
            TelemetryQueue::new(Flash::new(), 100..(2 * SECTOR_SIZE) as u32),
            Err(StorageError::InvalidRegion)
        ));
        assert!(matches!(
            TelemetryQueue::new(Flash::new(), 0..(SIZE + SECTOR_SIZE) as u32),
            Err(StorageError::InvalidRegion)
        ));
    }

    #[test]
    fn fifo_order_and_batches() {
        let mut queue = queue();
        block_on(async {
            assert!(queue.is_empty().await.unwrap());
            assert_eq!(queue.pop().await.unwrap(), None);
            for secs in 1..=10 {
                assert_eq!(
                    queue.push(&fix(secs)).await.unwrap(),
                    QueuePushOutcome::Stored
                );
            }
            assert_eq!(queue.len().await.unwrap(), 10);
            assert_eq!(queue.peek().await.unwrap(), Some(fix(1)));

            let mut batch = [fix(0); 4];
            assert_eq!(queue.peek_batch(&mut batch).await.unwrap(), 4);
            assert_eq!(batch, [fix(1), fix(2), fix(3), fix(4)]);
            // Peeking does not consume.
            assert_eq!(queue.peek_batch(&mut batch).await.unwrap(), 4);
            assert_eq!(batch[0], fix(1));

            assert_eq!(queue.pop_batch(4).await.unwrap(), 4);
            assert_eq!(queue.pop().await.unwrap(), Some(fix(5)));
            assert_eq!(queue.pop_batch(100).await.unwrap(), 5);
            assert!(queue.is_empty().await.unwrap());
        });
        let stats = queue.stats();
        assert_eq!(stats, QueueStats::default());
    }

    #[test]
    fn reopening_preserves_contents() {
        let mut queue = queue();
        block_on(async {
            for secs in 1..=5 {
                queue.push(&fix(secs)).await.unwrap();
            }
            queue.pop().await.unwrap();
        });
        let mut reopened = TelemetryQueue::new(queue.into_flash(), RANGE).unwrap();
        block_on(async {
            assert_eq!(reopened.len().await.unwrap(), 4);
            assert_eq!(reopened.pop().await.unwrap(), Some(fix(2)));
        });
    }

    #[test]
    fn full_queue_evicts_oldest_in_fifo_order() {
        let mut queue = queue();
        let mut evicted = 0;
        let mut pushed: u32 = 0;
        block_on(async {
            // Fill until the first eviction to measure the capacity...
            while evicted == 0 {
                pushed += 1;
                evicted += queue.push(&fix(pushed)).await.unwrap().evicted();
            }
            let capacity = pushed - 1;
            assert!(capacity > 300, "four 4 KiB pages hold ~380 of these fixes");
            // ...then push three times the capacity in total.
            let total = 3 * capacity;
            while pushed < total {
                pushed += 1;
                evicted += queue.push(&fix(pushed)).await.unwrap().evicted();
            }
            let remaining = u32::try_from(queue.len().await.unwrap()).unwrap();
            assert!(evicted > 0, "the queue must have wrapped");
            assert_eq!(
                remaining + evicted,
                total,
                "every fix is either kept or counted"
            );
            // What is left is exactly the newest `remaining` fixes, oldest first.
            for secs in (total - remaining + 1)..=total {
                assert_eq!(queue.pop().await.unwrap(), Some(fix(secs)));
            }
            assert!(queue.is_empty().await.unwrap());
        });
        assert_eq!(queue.stats().evicted, evicted);
        assert_eq!(queue.stats().formats, 0);
        let flash = queue.into_flash();
        assert_eq!(
            flash.stats().zero_to_one_bits,
            0,
            "never relies on 0->1 writes"
        );
    }

    #[test]
    fn undecodable_records_are_skipped_not_blocking() {
        let mut queue = queue();
        block_on(async {
            queue.push(&fix(1)).await.unwrap();
            // A CRC-valid record from a future format version, then garbage.
            let mut future = AlignedBuf::<12>::new();
            future.0[..6].copy_from_slice(
                &StoredRecordHeader::new(RecordKind::Telemetry, 6)
                    .unwrap()
                    .encode(),
            );
            future.0[2] = crate::FORMAT_VERSION + 1;
            queue.storage.push(&future.0, false).await.unwrap();
            let garbage = AlignedBuf::<8>([0xA5; 8]);
            queue.storage.push(&garbage.0, false).await.unwrap();
            queue.push(&fix(2)).await.unwrap();

            let mut batch = [fix(0); 4];
            assert_eq!(queue.peek_batch(&mut batch).await.unwrap(), 2);
            assert_eq!(&batch[..2], &[fix(1), fix(2)]);
            assert_eq!(queue.stats().skipped_invalid, 2);
            assert_eq!(queue.pop_batch(2).await.unwrap(), 2);
            assert!(queue.is_empty().await.unwrap());
        });
    }

    #[test]
    fn invalid_record_at_the_head_is_skipped_by_pop_batch() {
        let mut queue = queue();
        block_on(async {
            let garbage = AlignedBuf::<8>([0x00; 8]);
            queue.storage.push(&garbage.0, false).await.unwrap();
            queue.push(&fix(7)).await.unwrap();
            assert_eq!(queue.pop_batch(1).await.unwrap(), 1);
            assert_eq!(queue.stats().skipped_invalid, 1);
            assert!(queue.is_empty().await.unwrap());
        });
    }

    #[test]
    fn unrepairable_corruption_formats_instead_of_wedging() {
        let mut queue = queue();
        block_on(async {
            for secs in 1..=5 {
                queue.push(&fix(secs)).await.unwrap();
            }
        });
        let mut flash = queue.into_flash();
        // Every page claims to be closed: sequential-storage cannot find a
        // place to write ("all pages closed" is not repairable).
        for page in 0..4 {
            flash.image_mut()[page * SECTOR_SIZE..page * SECTOR_SIZE + 4].fill(0);
            flash.image_mut()[(page + 1) * SECTOR_SIZE - 4..(page + 1) * SECTOR_SIZE].fill(0);
        }
        let mut queue = TelemetryQueue::new(flash, RANGE).unwrap();
        block_on(async {
            assert_eq!(
                queue.push(&fix(99)).await.unwrap(),
                QueuePushOutcome::Stored
            );
            assert_eq!(queue.stats().formats, 1);
            assert_eq!(queue.pop().await.unwrap(), Some(fix(99)));
        });
    }

    #[test]
    fn implements_the_core_queue_port() {
        async fn through_port<Q: TelemetryQueuePort>(queue: &mut Q) -> usize {
            let fixes = [fix(1), fix(2), fix(3)];
            for item in &fixes {
                queue.push(item).await.ok();
            }
            let mut out = [fix(0); 8];
            let peeked = queue.peek_batch(&mut out).await.ok().unwrap_or(0);
            assert_eq!(&out[..peeked], &fixes);
            queue.pop_batch(peeked).await.ok().unwrap_or(0)
        }
        let mut queue = queue();
        assert_eq!(block_on(through_port(&mut queue)), 3);
    }
}
