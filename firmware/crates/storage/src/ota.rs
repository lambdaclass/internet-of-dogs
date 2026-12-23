//! Dual-slot over-the-air updates in the ESP-IDF layout, with automatic
//! rollback.
//!
//! The board's `partitions.csv` declares two app slots, `app0` (`ota_0`) and
//! `app1` (`ota_1`), and the 8 KiB `otadata` partition that tells the
//! ESP-IDF second-stage bootloader which one to boot. This module is the
//! portable engine over both, generic over any `embedded-storage-async`
//! `NorFlash` (the board's partition windows on target, `SimNorFlash` on
//! the host and in the on-target self-test):
//!
//! - [`OtaWriter`] streams a new image into the **inactive** slot: it
//!   refuses to touch the running slot, checks the ESP image magic
//!   ([`ESP_IMAGE_MAGIC`]), erases each sector right before its first byte
//!   is programmed, hashes the stream with SHA-256, and on
//!   [`OtaWriter::finish_and_verify`] compares the digest and then reads the
//!   whole image back from flash and hashes it again, so no bit that did not
//!   reach the flash intact can ever be activated.
//! - [`OtaDataStore`] reads and writes `otadata` exactly as the ESP-IDF
//!   bootloader does ([`OtaSelectEntry`], [`otadata_crc32`]):
//!   [`OtaDataStore::select_next_slot`] activates a verified image by
//!   writing **only** the inactive copy, [`OtaDataStore::mark_current_valid`]
//!   confirms a booted image, and
//!   [`OtaDataStore::mark_current_invalid_and_rollback`] rejects it so the
//!   bootloader boots the previous one.
//!
//! # `otadata` format (ESP-IDF `esp_ota_select_entry_t`)
//!
//! Two copies, one per 4 KiB sector (offsets `0x0000` and `0x1000`), each a
//! 32-byte little-endian entry:
//!
//! | Bytes    | Field                                                    |
//! | -------- | -------------------------------------------------------- |
//! | `0..4`   | `ota_seq` (`0xFFFF_FFFF`: erased)                        |
//! | `4..24`  | `seq_label` (unused by the bootloader; written `0xFF`)   |
//! | `24..28` | `ota_state` ([`OtaImageState`])                          |
//! | `28..32` | `crc`: [`otadata_crc32`] of the `ota_seq` bytes **only** |
//!
//! The bootloader boots slot `(ota_seq - 1) % 2` of the valid entry with the
//! highest `ota_seq`, ignoring entries whose CRC does not match or whose
//! state is `Invalid` or `Aborted`. With both copies erased (a fresh flash)
//! it boots `app0`. Built with `CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE`, it
//! also turns a `New` entry into `PendingVerify` when it boots it, and a
//! `PendingVerify` entry into `Aborted` on the next boot (the image never
//! confirmed itself), which rolls back automatically.
//! `OtaDataStore::simulate_bootloader_boot` (feature `sim`) models exactly
//! that.
//!
//! # Power loss
//!
//! Every `otadata` change rewrites a single copy (erase, then one 32-byte
//! write); the other copy is never touched in the same operation. A cut at
//! any point leaves the rewritten copy either intact, erased, or torn (its
//! CRC no longer matches), and the bootloader then falls back to the other
//! copy, or to `app0`. `tests/ota_power_loss.rs` replays a cut at every
//! write and erase of every operation and checks that the simulated
//! bootloader always selects a slot holding a complete, verified image.
//!
//! The module is `no_std`, allocation-free and free of `unsafe`: entries are
//! encoded and decoded field by field, never transmuted.

#[cfg(any(test, feature = "sim"))]
mod bootloader;
mod entry;
mod error;
mod otadata;
mod writer;

#[cfg(any(test, feature = "sim"))]
pub use bootloader::BootSelection;
pub use entry::{
    APP0_PARTITION_LABEL, APP1_PARTITION_LABEL, OTA_SELECT_ENTRY_LEN, OtaImageState,
    OtaSelectEntry, OtaSlot, otadata_crc32,
};
pub use error::{DigestCheck, OtaError};
pub use otadata::{
    BootVerdict, OTADATA_LEN, OTADATA_PARTITION_LABEL, OTADATA_SECTOR_LEN, OtaDataStore, OtaStatus,
};
pub use writer::{
    ESP_IMAGE_MAGIC, OTA_READBACK_CHUNK, OTA_WRITE_BLOCK, OtaWriter, OtaWrittenImage,
};

#[cfg(test)]
mod tests;
