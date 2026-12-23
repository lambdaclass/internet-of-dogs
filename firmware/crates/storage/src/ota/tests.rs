//! Unit tests: the `otadata` codec against esp-bootloader-esp-idf 0.6.0's
//! own byte vectors, the slot and sequence arithmetic, the bootloader's
//! selection rules, and the image writer's checks.

use core::ops::Range;
use std::vec::Vec;

use embassy_futures::block_on;

use super::otadata::next_seq_for;
use super::*;
use crate::sha256::sha256;
use crate::sim_flash::{SECTOR_SIZE, SimNorFlash};

/// `otadata` entries copied from esp-bootloader-esp-idf 0.6.0
/// (`src/ota.rs`, `mod tests`).
const SLOT_INITIAL: [u8; 32] = [0xFF; 32];
const SLOT_COUNT_1_UNDEFINED: [u8; 32] = [
    1, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
    255, 255, 255, 255, 255, 255, 255, 255, 154, 152, 67, 71,
];
const SLOT_COUNT_1_VALID: [u8; 32] = [
    1, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
    255, 255, 255, 255, 2, 0, 0, 0, 154, 152, 67, 71,
];
const SLOT_COUNT_2_NEW: [u8; 32] = [
    2, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
    255, 255, 255, 255, 0, 0, 0, 0, 116, 55, 246, 85,
];
const SLOT_COUNT_3_PENDING: [u8; 32] = [
    3, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255,
    255, 255, 255, 255, 1, 0, 0, 0, 17, 80, 74, 237,
];

type Otadata = SimNorFlash<{ 2 * SECTOR_SIZE }>;
const OTADATA: Range<u32> = 0..OTADATA_LEN;

fn store_with(first: &[u8; 32], second: &[u8; 32]) -> OtaDataStore<Otadata> {
    let mut flash = Otadata::new();
    flash.image_mut()[..32].copy_from_slice(first);
    flash.image_mut()[SECTOR_SIZE..SECTOR_SIZE + 32].copy_from_slice(second);
    OtaDataStore::new(flash, OTADATA).unwrap()
}

fn entry_bytes(seq: u32, state: OtaImageState) -> [u8; 32] {
    OtaSelectEntry::new(seq, state).encode()
}

#[test]
fn crc_matches_the_esp_idf_algorithm() {
    // esp-bootloader-esp-idf's vectors (the last four bytes of each entry).
    assert_eq!(otadata_crc32(1), 0x4743_989A);
    assert_eq!(otadata_crc32(2), 0x55F6_3774);
    assert_eq!(otadata_crc32(3), 0xED4A_5011);
    // zlib.crc32(seq.to_bytes(4, "little"), 0xFFFFFFFF), i.e. the ROM's
    // esp_rom_crc32_le(UINT32_MAX, ..).
    assert_eq!(otadata_crc32(4), 0x709D_68A8);
    assert_eq!(otadata_crc32(5), 0xC821_0FCD);
    assert_eq!(otadata_crc32(16), 0xAFE6_A860);
    assert_eq!(otadata_crc32(0xFFFF_FFFE), 0x99F8_B879);
    // Not the IEEE CRC-32 (initial value 0xFFFFFFFF, final XOR 0xFFFFFFFF),
    // whose value for [1, 0, 0, 0] is 0xA505DF1B.
    assert_ne!(otadata_crc32(1), 0xA505_DF1B);
}

#[test]
fn entries_decode_and_encode_like_the_bootloader_crate() {
    let cases = [
        (SLOT_COUNT_1_UNDEFINED, 1, OtaImageState::Undefined),
        (SLOT_COUNT_1_VALID, 1, OtaImageState::Valid),
        (SLOT_COUNT_2_NEW, 2, OtaImageState::New),
        (SLOT_COUNT_3_PENDING, 3, OtaImageState::PendingVerify),
    ];
    for (bytes, seq, state) in cases {
        let entry = OtaSelectEntry::decode(&bytes);
        assert_eq!(entry.ota_seq, seq);
        assert_eq!(entry.state(), Some(state));
        assert!(entry.is_valid() && entry.is_bootable(), "{entry}");
        assert_eq!(entry.encode(), bytes);
        assert_eq!(OtaSelectEntry::new(seq, state).encode(), bytes);
    }
    let erased = OtaSelectEntry::decode(&SLOT_INITIAL);
    assert_eq!(erased, OtaSelectEntry::ERASED);
    assert!(erased.is_uninitialized() && !erased.is_valid() && !erased.is_bootable());
    assert_eq!(std::format!("{erased}"), "erased");
}

#[test]
fn validity_follows_the_crc_and_the_state() {
    let good = OtaSelectEntry::new(7, OtaImageState::Valid);
    let mut bad_crc = good;
    bad_crc.crc ^= 1;
    assert!(!bad_crc.is_valid() && !bad_crc.is_bootable());
    assert!(std::format!("{bad_crc}").contains("CRC mismatch"));
    for state in [OtaImageState::Invalid, OtaImageState::Aborted] {
        let entry = good.with_state(state);
        assert!(entry.is_valid() && !entry.is_bootable());
    }
    // An undefined state value is bootable, as in the bootloader.
    let odd = OtaSelectEntry {
        ota_state: 0x77,
        ..good
    };
    assert_eq!(odd.state(), None);
    assert!(odd.is_bootable() && !odd.needs_verification());
    assert!(std::format!("{odd}").contains("state 0x77"));
}

#[test]
fn slots_and_states() {
    assert_eq!(OtaSlot::from_seq(1), OtaSlot::App0);
    assert_eq!(OtaSlot::from_seq(2), OtaSlot::App1);
    assert_eq!(OtaSlot::from_seq(3), OtaSlot::App0);
    assert_eq!(OtaSlot::from_seq(0), OtaSlot::App1, "the bootloader's wrap");
    for slot in [OtaSlot::App0, OtaSlot::App1] {
        assert_eq!(slot.other().other(), slot);
        assert_ne!(slot.other(), slot);
        assert_eq!(std::format!("{slot}"), slot.label());
    }
    assert_eq!((OtaSlot::App0.index(), OtaSlot::App1.index()), (0, 1));
    assert_eq!(OtaSlot::App1.label(), "app1");
    for raw in [0, 1, 2, 3, 4, u32::MAX] {
        let state = OtaImageState::from_raw(raw).unwrap();
        assert_eq!(state.raw(), raw);
        assert_eq!(state.is_bootable(), !matches!(raw, 3 | 4));
        assert_eq!(state.needs_verification(), matches!(raw, 0 | 1));
    }
    assert_eq!(OtaImageState::from_raw(5), None);
    assert_eq!(
        std::format!("{}", OtaImageState::PendingVerify),
        "PendingVerify"
    );
}

#[test]
fn next_sequence_is_strictly_higher_with_the_target_parity() {
    assert_eq!(next_seq_for(0, OtaSlot::App0), Some(1));
    assert_eq!(next_seq_for(0, OtaSlot::App1), Some(2));
    assert_eq!(next_seq_for(1, OtaSlot::App1), Some(2));
    assert_eq!(next_seq_for(1, OtaSlot::App0), Some(3));
    assert_eq!(next_seq_for(2, OtaSlot::App0), Some(3));
    assert_eq!(next_seq_for(2, OtaSlot::App1), Some(4));
    for highest in 0..64 {
        for slot in [OtaSlot::App0, OtaSlot::App1] {
            let seq = next_seq_for(highest, slot).unwrap();
            assert!(seq > highest && seq <= highest + 2);
            assert_eq!(OtaSlot::from_seq(seq), slot);
        }
    }
    // 0xFFFFFFFF is the erased value, never a sequence.
    // 0xFFFFFFFE maps to app1; the next app0 sequence would be 0xFFFFFFFF.
    assert_eq!(
        next_seq_for(u32::MAX - 2, OtaSlot::App1),
        Some(u32::MAX - 1)
    );
    assert_eq!(next_seq_for(u32::MAX - 2, OtaSlot::App0), None);
    assert_eq!(next_seq_for(u32::MAX - 1, OtaSlot::App0), None);
    assert_eq!(next_seq_for(u32::MAX - 1, OtaSlot::App1), None);
    assert_eq!(next_seq_for(u32::MAX, OtaSlot::App0), None);
}

#[test]
fn inspect_follows_the_bootloader_selection() {
    block_on(async {
        let mut store = store_with(&SLOT_INITIAL, &SLOT_INITIAL);
        let status = store.inspect().await.unwrap();
        assert_eq!(status, OtaStatus::Uninitialized);
        assert_eq!(status.boot_slot(), OtaSlot::App0);
        assert!(!status.needs_verification());

        // Highest bootable sequence wins, in either copy.
        let mut store = store_with(&SLOT_COUNT_1_VALID, &SLOT_COUNT_2_NEW);
        let status = store.inspect().await.unwrap();
        let OtaStatus::Active {
            sector, fallback, ..
        } = status
        else {
            panic!("{status:?}");
        };
        assert_eq!(sector, 1);
        assert_eq!(status.boot_slot(), OtaSlot::App1);
        assert!(status.needs_verification());
        assert_eq!(fallback.map(|entry| entry.ota_seq), Some(1));
        assert!(std::format!("{status}").contains("seq 2 -> app1, New in copy 1"));

        let mut store = store_with(&SLOT_COUNT_3_PENDING, &SLOT_COUNT_2_NEW);
        assert_eq!(store.inspect().await.unwrap().boot_slot(), OtaSlot::App0);

        // An Invalid newer entry is skipped; a torn one too.
        let invalid = entry_bytes(4, OtaImageState::Invalid);
        let mut store = store_with(&invalid, &SLOT_COUNT_1_VALID);
        let status = store.inspect().await.unwrap();
        assert_eq!(status.active().map(|entry| entry.ota_seq), Some(1));
        assert!(matches!(status, OtaStatus::Active { fallback: None, .. }));
        let mut torn = entry_bytes(4, OtaImageState::Valid);
        torn[28..].fill(0xFF);
        let mut store = store_with(&torn, &SLOT_COUNT_1_VALID);
        assert_eq!(
            store.inspect().await.unwrap().active().map(|e| e.ota_seq),
            Some(1)
        );

        // Nothing bootable, but not erased.
        let aborted = entry_bytes(2, OtaImageState::Aborted);
        let mut store = store_with(&aborted, &torn);
        let status = store.inspect().await.unwrap();
        assert_eq!(status, OtaStatus::NoBootableEntry);
        assert_eq!(status.boot_slot(), OtaSlot::App0);

        // A tie goes to the second copy, as in ESP-IDF's
        // `bootloader_common_select_otadata` and esp-bootloader-esp-idf.
        let mut store = store_with(&SLOT_COUNT_1_VALID, &SLOT_COUNT_1_UNDEFINED);
        assert!(matches!(
            store.inspect().await.unwrap(),
            OtaStatus::Active { sector: 1, .. }
        ));
        let mut store = store_with(&SLOT_COUNT_1_UNDEFINED, &SLOT_COUNT_1_VALID);
        let status = store.inspect().await.unwrap();
        assert!(matches!(status, OtaStatus::Active { sector: 1, .. }));
        assert_eq!(
            status.active().map(|entry| entry.ota_state),
            Some(OtaImageState::Valid.raw())
        );
        // A strictly higher first copy still wins.
        let mut store = store_with(&SLOT_COUNT_3_PENDING, &SLOT_COUNT_2_NEW);
        assert!(matches!(
            store.inspect().await.unwrap(),
            OtaStatus::Active { sector: 0, .. }
        ));
    });
}

#[test]
fn select_next_slot_writes_only_the_inactive_copy() {
    block_on(async {
        // Fresh flash: the first copy.
        let mut store = store_with(&SLOT_INITIAL, &SLOT_INITIAL);
        assert_eq!(store.select_next_slot(OtaSlot::App1).await.unwrap(), 2);
        let entries = store.read_entries().await.unwrap();
        assert_eq!(entries[0], OtaSelectEntry::new(2, OtaImageState::New));
        assert!(entries[1].is_uninitialized());

        // Active in the first copy: the second is written, the first kept.
        let mut store = store_with(&SLOT_COUNT_1_VALID, &SLOT_INITIAL);
        let before = store.flash_mut().image()[..SECTOR_SIZE].to_vec();
        assert_eq!(store.select_next_slot(OtaSlot::App1).await.unwrap(), 2);
        assert_eq!(&store.flash_mut().image()[..SECTOR_SIZE], before.as_slice());
        let stats = store.flash_mut().stats();
        assert_eq!((stats.erases, stats.writes), (1, 1));
        assert_eq!(
            store.inspect().await.unwrap().active().copied(),
            Some(OtaSelectEntry::new(2, OtaImageState::New))
        );

        // Strictly above every valid sequence, even an Invalid one.
        let invalid = entry_bytes(6, OtaImageState::Invalid);
        let mut store = store_with(&invalid, &entry_bytes(5, OtaImageState::Valid));
        assert_eq!(store.select_next_slot(OtaSlot::App1).await.unwrap(), 8);
        let entries = store.read_entries().await.unwrap();
        assert_eq!(entries[0].ota_seq, 8, "replaces the inactive copy");
        assert_eq!(entries[1].ota_seq, 5, "the active copy is untouched");
    });
}

#[test]
fn mark_valid_and_rollback_rules() {
    block_on(async {
        // Erased otadata: app0 booted by the fallback, nothing to confirm or
        // roll back to.
        let mut store = store_with(&SLOT_INITIAL, &SLOT_INITIAL);
        assert_eq!(store.mark_current_valid(OtaSlot::App0).await, Ok(false));
        assert_eq!(
            store.mark_current_invalid_and_rollback(OtaSlot::App0).await,
            Err(OtaError::NoRollbackTarget)
        );
        assert_eq!(store.flash_mut().mutating_ops(), 0);

        // Pending app1 with a valid app0 behind it.
        let pending = entry_bytes(2, OtaImageState::PendingVerify);
        let mut store = store_with(&SLOT_COUNT_1_VALID, &pending);
        assert_eq!(
            store.mark_current_valid(OtaSlot::App0).await,
            Err(OtaError::SlotMismatch {
                selected: OtaSlot::App1,
                running: OtaSlot::App0
            })
        );
        assert_eq!(store.mark_current_valid(OtaSlot::App1).await, Ok(true));
        assert_eq!(store.mark_current_valid(OtaSlot::App1).await, Ok(false));
        let status = store.inspect().await.unwrap();
        assert_eq!(
            status.active().copied(),
            Some(OtaSelectEntry::new(2, OtaImageState::Valid))
        );

        // Rollback of a pending app1 to app0.
        let mut store = store_with(&SLOT_COUNT_1_VALID, &pending);
        assert_eq!(
            store.mark_current_invalid_and_rollback(OtaSlot::App1).await,
            Ok(OtaSlot::App0)
        );
        assert_eq!(
            store.read_entries().await.unwrap()[1],
            OtaSelectEntry::new(2, OtaImageState::Invalid)
        );
        assert_eq!(
            store.simulate_bootloader_boot().await.unwrap().slot,
            OtaSlot::App0
        );

        // app1 with no bootable entry behind it: the bootloader's app0
        // fallback is the target.
        let mut store = store_with(&SLOT_INITIAL, &pending);
        assert_eq!(
            store.mark_current_invalid_and_rollback(OtaSlot::App1).await,
            Ok(OtaSlot::App0)
        );

        // app0 with nothing behind it: refused, nothing written.
        let mut store = store_with(&entry_bytes(3, OtaImageState::PendingVerify), &SLOT_INITIAL);
        assert_eq!(
            store.mark_current_invalid_and_rollback(OtaSlot::App0).await,
            Err(OtaError::NoRollbackTarget)
        );
        // app0 whose fallback entry also selects app0: refused.
        let mut store = store_with(
            &entry_bytes(3, OtaImageState::PendingVerify),
            &SLOT_COUNT_1_VALID,
        );
        assert_eq!(
            store.mark_current_invalid_and_rollback(OtaSlot::App0).await,
            Err(OtaError::NoRollbackTarget)
        );
        assert_eq!(store.flash_mut().mutating_ops(), 0);
    });
}

#[test]
fn confirm_boot_only_acts_on_a_pending_running_image() {
    block_on(async {
        let new = entry_bytes(2, OtaImageState::New);
        let mut store = store_with(&SLOT_COUNT_1_VALID, &new);
        assert_eq!(
            store.confirm_boot(OtaSlot::App0, false).await,
            Ok(BootVerdict::NothingPending),
            "the bootloader fell back: not ours to judge"
        );
        assert_eq!(
            store.confirm_boot(OtaSlot::App1, true).await,
            Ok(BootVerdict::MarkedValid)
        );
        assert_eq!(
            store.confirm_boot(OtaSlot::App1, false).await,
            Ok(BootVerdict::NothingPending),
            "a confirmed image is never rolled back by the gate"
        );

        let mut store = store_with(&SLOT_COUNT_1_VALID, &new);
        assert_eq!(
            store.confirm_boot(OtaSlot::App1, false).await,
            Ok(BootVerdict::RolledBack(OtaSlot::App0))
        );
    });
}

#[test]
fn no_update_while_the_running_image_is_unconfirmed() {
    block_on(async {
        // Fresh flash, or a confirmed image: updates are allowed.
        let mut store = store_with(&SLOT_INITIAL, &SLOT_INITIAL);
        assert_eq!(store.check_update_allowed(OtaSlot::App0).await, Ok(()));
        let mut store = store_with(&SLOT_COUNT_1_VALID, &SLOT_INITIAL);
        assert_eq!(store.check_update_allowed(OtaSlot::App0).await, Ok(()));

        // app1 New / PendingVerify and running: app0 is the rollback image.
        for state in [OtaImageState::New, OtaImageState::PendingVerify] {
            let pending = entry_bytes(2, state);
            let mut store = store_with(&SLOT_COUNT_1_VALID, &pending);
            let before = store.flash_mut().image().to_vec();
            assert_eq!(
                store.check_update_allowed(OtaSlot::App1).await,
                Err(OtaError::RunningUnconfirmed(OtaSlot::App1))
            );
            assert!(store.flash_mut().image() == before.as_slice());
            // The bootloader fell back to app0: app1 is the broken image.
            assert_eq!(store.check_update_allowed(OtaSlot::App0).await, Ok(()));
            // Once confirmed, the update may proceed.
            assert_eq!(store.mark_current_valid(OtaSlot::App1).await, Ok(true));
            assert_eq!(store.check_update_allowed(OtaSlot::App1).await, Ok(()));
        }
    });
}

#[test]
fn simulated_bootloader_transitions() {
    block_on(async {
        // Fresh flash: app0, and seq 1 Valid recorded in the first copy.
        let mut store = store_with(&SLOT_INITIAL, &SLOT_INITIAL);
        let boot = store.simulate_bootloader_boot().await.unwrap();
        assert_eq!(boot.slot, OtaSlot::App0);
        assert_eq!(
            boot.entry,
            Some(OtaSelectEntry::new(1, OtaImageState::Valid))
        );
        assert_eq!(
            store.read_entries().await.unwrap()[0],
            OtaSelectEntry::new(1, OtaImageState::Valid)
        );

        // New -> PendingVerify on its first boot, Aborted on the next.
        let mut store = store_with(&SLOT_COUNT_1_VALID, &SLOT_COUNT_2_NEW);
        let boot = store.simulate_bootloader_boot().await.unwrap();
        assert_eq!(boot.slot, OtaSlot::App1);
        assert_eq!(
            boot.entry.and_then(|entry| entry.state()),
            Some(OtaImageState::PendingVerify)
        );
        let boot = store.simulate_bootloader_boot().await.unwrap();
        assert_eq!(boot.slot, OtaSlot::App0, "unconfirmed: rolled back");
        assert_eq!(
            store.read_entries().await.unwrap()[1].state(),
            Some(OtaImageState::Aborted)
        );

        // Both explicitly rejected: app0, without rewriting otadata.
        let mut store = store_with(
            &entry_bytes(3, OtaImageState::Invalid),
            &entry_bytes(2, OtaImageState::Aborted),
        );
        let boot = store.simulate_bootloader_boot().await.unwrap();
        assert_eq!((boot.slot, boot.entry), (OtaSlot::App0, None));
        assert_eq!(store.flash_mut().mutating_ops(), 0);

        // A torn copy next to an erased one: app0, nothing written.
        let mut torn = entry_bytes(2, OtaImageState::New);
        torn[28..].fill(0xFF);
        torn[24..28].fill(0x00);
        let mut store = store_with(&torn, &SLOT_INITIAL);
        let ops = store.flash_mut().mutating_ops();
        let boot = store.simulate_bootloader_boot().await.unwrap();
        assert_eq!(boot.slot, OtaSlot::App0);
        assert_eq!(store.flash_mut().mutating_ops(), ops);
    });
}

#[test]
fn otadata_region_is_checked() {
    let flash = SimNorFlash::<{ 4 * SECTOR_SIZE }>::new();
    assert!(OtaDataStore::new(flash.clone(), 0..OTADATA_LEN).is_ok());
    assert!(OtaDataStore::new(flash.clone(), 0x2000..0x4000).is_ok());
    for bad in [0..0x1000, 0..0x3000, 0x800..0x2800, 0x3000..0x5000] {
        assert_eq!(
            OtaDataStore::new(flash.clone(), bad.clone()).err(),
            Some(OtaError::InvalidRegion),
            "{bad:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Writer
// ---------------------------------------------------------------------------

type AppFlash = SimNorFlash<{ 4 * SECTOR_SIZE }>;
const SLOT: Range<u32> = 0..(3 * SECTOR_SIZE) as u32;

fn image(len: usize) -> Vec<u8> {
    let mut bytes: Vec<u8> = (0..len)
        .map(|i| u8::try_from((i * 31 + i / 7) % 251).unwrap())
        .collect();
    if let Some(first) = bytes.first_mut() {
        *first = ESP_IMAGE_MAGIC;
    }
    bytes
}

fn write_all(writer: &mut OtaWriter<&mut AppFlash>, image: &[u8], chunk: usize) {
    block_on(async {
        for piece in image.chunks(chunk) {
            writer.write_chunk(piece).await.unwrap();
        }
    });
}

#[test]
fn an_image_is_written_padded_and_verified() {
    // Lengths around the block, sector and word boundaries, odd chunking.
    for (len, chunk) in [
        (1, 1),
        (3, 7),
        (255, 64),
        (256, 256),
        (257, 100),
        (4095, 512),
        (4096, 4096),
        (4097, 333),
        (3 * SECTOR_SIZE, 512),
    ] {
        let mut flash = AppFlash::new();
        flash.image_mut().fill(0x00);
        let image = image(len);
        let digest = sha256(&image);
        let mut writer = OtaWriter::new(&mut flash, SLOT, OtaSlot::App0, OtaSlot::App1).unwrap();
        write_all(&mut writer, &image, chunk);
        let written = block_on(writer.finish_and_verify(&digest)).unwrap();
        assert_eq!(written.slot, OtaSlot::App1);
        assert_eq!(written.len as usize, len);
        assert_eq!(written.sha256, digest);
        assert_eq!(&flash.image()[..len], image.as_slice(), "len {len}");
        // Padding to the word, erased bytes after it, untouched past the
        // last erased sector, never a 0 -> 1 program.
        let padded = len.next_multiple_of(4);
        assert!(flash.image()[len..padded].iter().all(|&b| b == 0xFF));
        let erased = len.next_multiple_of(SECTOR_SIZE);
        assert!(flash.image()[padded..erased].iter().all(|&b| b == 0xFF));
        assert!(flash.image()[erased..].iter().all(|&b| b == 0x00));
        let stats = flash.stats();
        assert_eq!(stats.erases as usize, len.div_ceil(SECTOR_SIZE));
        assert_eq!(stats.writes as usize, len.div_ceil(OTA_WRITE_BLOCK));
        assert_eq!(stats.zero_to_one_bits, 0);
    }
}

#[test]
fn the_running_slot_is_refused_before_any_flash_access() {
    let mut flash = AppFlash::new();
    for slot in [OtaSlot::App0, OtaSlot::App1] {
        assert_eq!(
            OtaWriter::new(&mut flash, SLOT, slot, slot).err(),
            Some(OtaError::TargetIsRunning(slot))
        );
    }
    let stats = flash.stats();
    assert_eq!((stats.reads, stats.writes, stats.erases), (0, 0, 0));
}

#[test]
fn bad_regions_are_refused() {
    let mut flash = AppFlash::new();
    for bad in [0..0, 0..100, 100..4096, 0..(5 * SECTOR_SIZE) as u32] {
        assert_eq!(
            OtaWriter::new(&mut flash, bad.clone(), OtaSlot::App0, OtaSlot::App1).err(),
            Some(OtaError::InvalidRegion),
            "{bad:?}"
        );
    }
}

#[test]
fn a_foreign_image_is_refused_at_its_first_byte() {
    let mut flash = AppFlash::new();
    let mut writer = OtaWriter::new(&mut flash, SLOT, OtaSlot::App1, OtaSlot::App0).unwrap();
    block_on(async {
        writer.write_chunk(&[]).await.unwrap();
        assert_eq!(
            writer.write_chunk(b"PK\x03\x04").await,
            Err(OtaError::BadImageMagic(b'P'))
        );
        assert_eq!(
            writer.write_chunk(&image(16)).await,
            Err(OtaError::WriterFailed)
        );
        assert_eq!(
            writer.finish_and_verify(&[0; 32]).await,
            Err(OtaError::WriterFailed)
        );
    });
    assert_eq!(flash.mutating_ops(), 0);
}

#[test]
fn an_oversized_image_is_refused() {
    let mut flash = AppFlash::new();
    let mut writer = OtaWriter::new(&mut flash, SLOT, OtaSlot::App0, OtaSlot::App1).unwrap();
    let image = image(3 * SECTOR_SIZE + 1);
    block_on(async {
        writer.write_chunk(&image[..3 * SECTOR_SIZE]).await.unwrap();
        assert_eq!(
            writer.write_chunk(&image[3 * SECTOR_SIZE..]).await,
            Err(OtaError::ImageTooLarge {
                capacity: 3 * SECTOR_SIZE as u32
            })
        );
        assert_eq!(
            writer.finish_and_verify(&sha256(&image)).await,
            Err(OtaError::WriterFailed)
        );
    });
    // Nothing beyond the slot was touched.
    assert!(flash.image()[3 * SECTOR_SIZE..].iter().all(|&b| b == 0xFF));
}

#[test]
fn digests_are_checked_on_the_stream_and_on_the_flash() {
    let image = image(5000);
    let digest = sha256(&image);

    let mut flash = AppFlash::new();
    let mut writer = OtaWriter::new(&mut flash, SLOT, OtaSlot::App0, OtaSlot::App1).unwrap();
    write_all(&mut writer, &image, 512);
    let mut wrong = digest;
    wrong[31] ^= 1;
    assert_eq!(
        block_on(writer.finish_and_verify(&wrong)),
        Err(OtaError::DigestMismatch(DigestCheck::Stream))
    );

    // One bit rots in flash after it was programmed: the read-back catches
    // what the stream digest cannot. (19 full blocks, 4864 B, are on flash
    // before the finish; the rest is still buffered.)
    for bit in [0, 8 * 4095 + 3, 8 * 4863 + 7] {
        let mut flash = AppFlash::new();
        let mut writer = OtaWriter::new(&mut flash, SLOT, OtaSlot::App0, OtaSlot::App1).unwrap();
        write_all(&mut writer, &image, 512);
        writer.flash_mut().image_mut()[bit / 8] ^= 1 << (bit % 8);
        assert_eq!(
            block_on(writer.finish_and_verify(&digest)),
            Err(OtaError::DigestMismatch(DigestCheck::Readback)),
            "bit {bit}"
        );
    }

    let mut flash = AppFlash::new();
    let mut writer = OtaWriter::new(&mut flash, SLOT, OtaSlot::App0, OtaSlot::App1).unwrap();
    assert_eq!(
        block_on(writer.finish_and_verify(&sha256(&[]))),
        Err(OtaError::EmptyImage)
    );
}

#[test]
fn readback_works_with_word_reads() {
    let mut flash = SimNorFlash::<{ 4 * SECTOR_SIZE }, 4>::new();
    let image = image(4099);
    let digest = sha256(&image);
    let mut writer = OtaWriter::new(&mut flash, SLOT, OtaSlot::App0, OtaSlot::App1).unwrap();
    block_on(async {
        for piece in image.chunks(300) {
            writer.write_chunk(piece).await.unwrap();
        }
        assert!(writer.finish_and_verify(&digest).await.is_ok());
    });
}

#[test]
fn errors_render() {
    for (error, text) in [
        (OtaError::TargetIsRunning(OtaSlot::App1), "running app1"),
        (
            OtaError::RunningUnconfirmed(OtaSlot::App1),
            "app1 is not confirmed",
        ),
        (OtaError::BadImageMagic(0x50), "0x50"),
        (OtaError::ImageTooLarge { capacity: 4096 }, "4096-byte"),
        (
            OtaError::DigestMismatch(DigestCheck::Readback),
            "read back from flash",
        ),
        (
            OtaError::SlotMismatch {
                selected: OtaSlot::App1,
                running: OtaSlot::App0,
            },
            "selects app1",
        ),
    ] {
        assert!(std::format!("{error}").contains(text), "{error}");
    }
}
