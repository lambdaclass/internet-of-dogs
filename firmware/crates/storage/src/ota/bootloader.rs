//! A model of the ESP-IDF bootloader's side of `otadata` (feature `sim`).

use embedded_storage_async::nor_flash::NorFlash;

use super::otadata::active_index;
use super::{OtaDataStore, OtaError, OtaImageState, OtaSelectEntry, OtaSlot};

/// What [`OtaDataStore::simulate_bootloader_boot`] boots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BootSelection {
    /// The slot booted.
    pub slot: OtaSlot,
    /// The selected entry after the bootloader's own update (`New` becomes
    /// `PendingVerify`); `None` when it fell back to `app0` without one.
    pub entry: Option<OtaSelectEntry>,
}

impl<F: NorFlash> OtaDataStore<F> {
    /// Host-side model of the ESP-IDF second-stage bootloader (v5,
    /// `bootloader_utility_get_selected_boot_partition` built with
    /// `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE`, no factory partition, two
    /// OTA slots, both images loadable), including its writes:
    ///
    /// 1. every `PendingVerify` copy becomes `Aborted` (it never confirmed);
    /// 2. if both copies are erased, `Invalid` or `Aborted`, it boots
    ///    `app0`, and if both are erased or fail their CRC it records
    ///    `ota_seq = 1`, `Valid` in the first copy (`set_actual_ota_seq`);
    /// 3. otherwise it boots the bootable entry with the highest `ota_seq`
    ///    (a `New` one becomes `PendingVerify`), or `app0` if none is
    ///    bootable.
    ///
    /// Called by this crate's tests, by `host-sim` and by the board's
    /// on-target OTA self-tests, all on RAM flash. No production path calls
    /// it: the real boot is the bootloader's own.
    ///
    /// # Errors
    ///
    /// [`OtaError::Flash`].
    pub async fn simulate_bootloader_boot(&mut self) -> Result<BootSelection, OtaError> {
        let mut entries = self.read_entries().await?;
        for (sector, entry) in (0_u8..).zip(entries.iter_mut()) {
            if entry.ota_state == OtaImageState::PendingVerify.raw() {
                *entry = OtaSelectEntry {
                    ota_state: OtaImageState::Aborted.raw(),
                    ..*entry
                };
                self.write_entry(sector, entry).await?;
            }
        }

        if entries.iter().all(OtaSelectEntry::is_marked_unbootable) {
            let initial = entries
                .iter()
                .all(|entry| entry.is_uninitialized() || !entry.is_valid());
            if !initial {
                return Ok(BootSelection {
                    slot: OtaSlot::App0,
                    entry: None,
                });
            }
            let entry = OtaSelectEntry::new(1, OtaImageState::Valid);
            self.write_entry(0, &entry).await?;
            return Ok(BootSelection {
                slot: OtaSlot::App0,
                entry: Some(entry),
            });
        }

        let Some((sector, mut entry)) = active_index(&entries)
            .and_then(|index| entries.get(usize::from(index)).map(|entry| (index, *entry)))
        else {
            // "ota data partition invalid and no factory, will try all
            // partitions": app0 boots, nothing is written.
            return Ok(BootSelection {
                slot: OtaSlot::App0,
                entry: None,
            });
        };
        if entry.ota_state == OtaImageState::New.raw() {
            entry = OtaSelectEntry {
                ota_state: OtaImageState::PendingVerify.raw(),
                ..entry
            };
            self.write_entry(sector, &entry).await?;
        }
        Ok(BootSelection {
            slot: entry.slot(),
            entry: Some(entry),
        })
    }
}
