//! Dual-slot OTA over simulated ESP32-S3 NOR flash: the whole update
//! lifecycle, and a power cut at every flash write and erase of every
//! `otadata` operation.
//!
//! Two simulated devices: the 8 KiB `otadata` partition and the two app
//! slots (`app0`, `app1`). After each cut the "reboot" runs
//! `OtaDataStore::simulate_bootloader_boot` (the ESP-IDF bootloader with
//! rollback enabled, writes included) and checks that it never fails and
//! always boots a slot that holds a complete, verified image, never a
//! half-written or unverified one. The replays run under every `Tear` mode
//! and with 1- and 4-byte flash reads.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test-only crate: helpers outside #[test] fns must fail loudly too"
)]

use std::ops::Range;

use embassy_futures::block_on;
use storage::ota::{
    BootSelection, BootVerdict, DigestCheck, ESP_IMAGE_MAGIC, OTADATA_LEN, OtaDataStore, OtaError,
    OtaImageState, OtaSelectEntry, OtaSlot, OtaStatus, OtaWriter,
};
use storage::sha256::sha256;
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash, Tear};

const OTADATA: Range<u32> = 0..OTADATA_LEN;
type Otadata<const R: usize> = SimNorFlash<{ 2 * SECTOR_SIZE }, R>;

/// Each app slot: four 4 KiB sectors.
const SLOT_LEN: usize = 4 * SECTOR_SIZE;
type Apps = SimNorFlash<{ 2 * SLOT_LEN }>;

fn slot_range(slot: OtaSlot) -> Range<u32> {
    let start = u32::from(slot.index()) * SLOT_LEN as u32;
    start..start + SLOT_LEN as u32
}

/// A deterministic image of `len` bytes, starting with the ESP magic.
fn image(len: usize, seed: u8) -> Vec<u8> {
    let mut state = u32::from(seed).wrapping_mul(2_654_435_761).wrapping_add(1);
    let mut bytes: Vec<u8> = (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state.to_le_bytes()[0]
        })
        .collect();
    bytes[0] = ESP_IMAGE_MAGIC;
    bytes
}

fn otadata_with<const R: usize>(
    first: Option<OtaSelectEntry>,
    second: Option<OtaSelectEntry>,
) -> Otadata<R> {
    let mut flash = Otadata::<R>::new();
    for (offset, entry) in [(0, first), (SECTOR_SIZE, second)] {
        if let Some(entry) = entry {
            flash.image_mut()[offset..offset + 32].copy_from_slice(&entry.encode());
        }
    }
    flash
}

fn entry(seq: u32, state: OtaImageState) -> Option<OtaSelectEntry> {
    Some(OtaSelectEntry::new(seq, state))
}

/// The collar's flash: `otadata`, both slots, and which slots hold a
/// complete image verified against its SHA-256.
struct Device<const R: usize> {
    otadata: Otadata<R>,
    apps: Apps,
    verified: [bool; 2],
}

impl<const R: usize> Device<R> {
    /// A fresh `espflash flash`: the factory image in `app0`, `otadata`
    /// erased.
    fn factory() -> Self {
        let mut device = Self {
            otadata: Otadata::new(),
            apps: Apps::new(),
            verified: [false; 2],
        };
        // The factory image is written by espflash, not by the OTA path,
        // but goes through the same writer here (running "app1" is a
        // stand-in: nothing runs yet).
        device.install(OtaSlot::App1, OtaSlot::App0, &image(9_000, 0));
        device
    }

    fn store(&mut self) -> OtaDataStore<&mut Otadata<R>> {
        OtaDataStore::new(&mut self.otadata, OTADATA).unwrap()
    }

    /// Writes and verifies `image` into `target` while running `running`.
    fn install(&mut self, running: OtaSlot, target: OtaSlot, image: &[u8]) {
        self.verified[usize::from(target.index())] = false;
        let mut writer =
            OtaWriter::new(&mut self.apps, slot_range(target), running, target).unwrap();
        block_on(async {
            for piece in image.chunks(512) {
                writer.write_chunk(piece).await.unwrap();
            }
            let written = writer.finish_and_verify(&sha256(image)).await.unwrap();
            assert_eq!(written.slot, target);
        });
        self.verified[usize::from(target.index())] = true;
    }

    /// A reset: the bootloader runs. The booted slot must hold a verified
    /// image.
    fn boot(&mut self) -> BootSelection {
        let boot = block_on(self.store().simulate_bootloader_boot()).unwrap();
        assert!(
            self.verified[usize::from(boot.slot.index())],
            "bricked: booted {} without a verified image",
            boot.slot
        );
        boot
    }

    fn state_of(boot: &BootSelection) -> Option<OtaImageState> {
        boot.entry.and_then(|entry| entry.state())
    }
}

#[test]
fn full_dual_slot_lifecycle() {
    lifecycle::<1>();
    lifecycle::<4>();
}

fn lifecycle<const R: usize>() {
    let mut device = Device::<R>::factory();

    // First boot of a fresh flash: app0, seq 1 Valid recorded.
    let boot = device.boot();
    assert_eq!(boot.slot, OtaSlot::App0);
    assert_eq!(Device::<R>::state_of(&boot), Some(OtaImageState::Valid));

    // OTA #1 into app1, activated.
    device.install(OtaSlot::App0, OtaSlot::App1, &image(11_111, 1));
    assert_eq!(
        block_on(device.store().select_next_slot(OtaSlot::App1)),
        Ok(2)
    );
    let boot = device.boot();
    assert_eq!(boot.slot, OtaSlot::App1);
    assert_eq!(
        Device::<R>::state_of(&boot),
        Some(OtaImageState::PendingVerify)
    );
    // The health gate passes: Valid.
    assert_eq!(
        block_on(device.store().confirm_boot(OtaSlot::App1, true)),
        Ok(BootVerdict::MarkedValid)
    );
    let boot = device.boot();
    assert_eq!(
        (boot.slot, Device::<R>::state_of(&boot)),
        (OtaSlot::App1, Some(OtaImageState::Valid))
    );

    // OTA #2 into app0 (the running app1 is refused as a target).
    assert_eq!(
        OtaWriter::new(
            &mut device.apps,
            slot_range(OtaSlot::App1),
            OtaSlot::App1,
            OtaSlot::App1
        )
        .err(),
        Some(OtaError::TargetIsRunning(OtaSlot::App1))
    );
    device.install(OtaSlot::App1, OtaSlot::App0, &image(7_777, 2));
    assert_eq!(
        block_on(device.store().select_next_slot(OtaSlot::App0)),
        Ok(3)
    );
    let boot = device.boot();
    assert_eq!(
        (boot.slot, Device::<R>::state_of(&boot)),
        (OtaSlot::App0, Some(OtaImageState::PendingVerify))
    );
    // A self-test fails: forced rollback to app1.
    assert_eq!(
        block_on(device.store().confirm_boot(OtaSlot::App0, false)),
        Ok(BootVerdict::RolledBack(OtaSlot::App1))
    );
    let boot = device.boot();
    assert_eq!(
        (boot.slot, Device::<R>::state_of(&boot)),
        (OtaSlot::App1, Some(OtaImageState::Valid))
    );
    let entries = block_on(device.store().read_entries()).unwrap();
    assert_eq!(entries[0], OtaSelectEntry::new(3, OtaImageState::Invalid));

    // OTA #3 into app0 again, but the new image dies before its gate:
    // the bootloader aborts it on the next reset (automatic rollback).
    device.install(OtaSlot::App1, OtaSlot::App0, &image(8_888, 3));
    assert_eq!(
        block_on(device.store().select_next_slot(OtaSlot::App0)),
        Ok(5)
    );
    assert_eq!(device.boot().slot, OtaSlot::App0);
    let boot = device.boot();
    assert_eq!(boot.slot, OtaSlot::App1, "unconfirmed image rolled back");
    let status = block_on(device.store().inspect()).unwrap();
    assert_eq!(status.boot_slot(), OtaSlot::App1);
    assert!(!status.needs_verification());
}

#[test]
fn rejected_images_leave_otadata_untouched() {
    let mut device = Device::<1>::factory();
    device.boot();
    let before = *device.otadata.image();
    let ops_before = device.otadata.mutating_ops();
    let good = image(6_000, 9);
    let digest = sha256(&good);

    // Wrong SHA-256, a bit flipped in flash before the read-back, a
    // foreign image, an oversized one.
    let mut wrong = digest;
    wrong[0] ^= 0x80;
    let attempts: [(&[u8], [u8; 32], bool, OtaError); 4] = [
        (
            &good,
            wrong,
            false,
            OtaError::DigestMismatch(DigestCheck::Stream),
        ),
        (
            &good,
            digest,
            true,
            OtaError::DigestMismatch(DigestCheck::Readback),
        ),
        (
            b"\x7fELF not an app",
            digest,
            false,
            OtaError::BadImageMagic(0x7F),
        ),
        (
            &image(SLOT_LEN + 1, 4),
            digest,
            false,
            OtaError::ImageTooLarge {
                capacity: SLOT_LEN as u32,
            },
        ),
    ];
    for (bytes, expected, flip, error) in attempts {
        let mut writer = OtaWriter::new(
            &mut device.apps,
            slot_range(OtaSlot::App1),
            OtaSlot::App0,
            OtaSlot::App1,
        )
        .unwrap();
        let result = block_on(async {
            for piece in bytes.chunks(512) {
                writer.write_chunk(piece).await?;
            }
            if flip {
                writer.flash_mut().image_mut()[SLOT_LEN + 1000] ^= 0x04;
            }
            writer.finish_and_verify(&expected).await
        });
        assert_eq!(result, Err(error));
        // The caller activates only on success: otadata is as it was.
        assert_eq!(device.otadata.image(), &before);
        assert_eq!(device.otadata.mutating_ops(), ops_before);
        assert_eq!(device.boot().slot, OtaSlot::App0);
    }
}

#[test]
fn the_running_slot_is_never_written() {
    let mut apps = Apps::new();
    for slot in [OtaSlot::App0, OtaSlot::App1] {
        assert_eq!(
            OtaWriter::new(&mut apps, slot_range(slot), slot, slot).err(),
            Some(OtaError::TargetIsRunning(slot))
        );
    }
    let stats = apps.stats();
    assert_eq!((stats.reads, stats.writes, stats.erases), (0, 0, 0));
}

/// One `otadata` operation.
#[derive(Clone, Copy, Debug)]
enum Op {
    Select(OtaSlot),
    MarkValid(OtaSlot),
    Rollback(OtaSlot),
    /// The bootloader's own rewrite (`New` -> `PendingVerify`, `Aborted`).
    Boot,
}

fn run<const R: usize>(flash: &mut Otadata<R>, op: Op) -> Result<(), OtaError> {
    let mut store = OtaDataStore::new(flash, OTADATA).unwrap();
    block_on(async {
        match op {
            Op::Select(slot) => store.select_next_slot(slot).await.map(drop),
            Op::MarkValid(slot) => store.mark_current_valid(slot).await.map(drop),
            Op::Rollback(slot) => store
                .mark_current_invalid_and_rollback(slot)
                .await
                .map(drop),
            Op::Boot => store.simulate_bootloader_boot().await.map(drop),
        }
    })
}

/// Replays `op` from `start` with the power cut at each of its writes and
/// erases, under each tear mode; after each cut, boots `device` (whose
/// `otadata` is the torn one) and hands the boot to `check`. Returns the
/// number of replays.
fn replay<const R: usize>(
    start: &Otadata<R>,
    verified: [bool; 2],
    op: Op,
    mut check: impl FnMut(&mut Device<R>, BootSelection, &str),
) -> usize {
    let mut clean = start.clone();
    let before = clean.mutating_ops();
    run(&mut clean, op).unwrap();
    let ops = clean.mutating_ops() - before;
    assert!(ops > 0, "{op:?} wrote nothing");

    let mut replays = 0;
    for n in 1..=ops {
        for tear in Tear::ALL {
            let mut otadata = start.clone();
            otadata.fail_after_ops(n, tear);
            assert!(run(&mut otadata, op).is_err(), "{op:?} ignored the cut");
            otadata.restore_power();
            let mut device = Device {
                otadata,
                apps: Apps::new(),
                verified,
            };
            let context = format!("{op:?}, cut at op {n}/{ops}, {tear:?}, reads of {R} B");
            let boot = device.boot();
            check(&mut device, boot, &context);
            replays += 1;
        }
    }
    replays
}

#[test]
fn power_cuts_never_brick_the_collar() {
    let replays = power_cuts::<1>() + power_cuts::<4>();
    // Seven scenarios, each rewriting one copy (an erase and a write), each
    // cut under every tear mode, with both read sizes.
    assert_eq!(replays, 2 * 7 * 2 * Tear::ALL.len());
}

fn power_cuts<const R: usize>() -> usize {
    let both = [true, true];
    let mut replays = 0;

    // Activation of app1 next to the bootloader's seq 1: the old selection
    // or the new one, never anything torn.
    let start = otadata_with::<R>(entry(1, OtaImageState::Valid), None);
    replays += replay(
        &start,
        both,
        Op::Select(OtaSlot::App1),
        |device, boot, context| {
            match boot.slot {
                OtaSlot::App0 => {
                    assert_eq!(boot.entry, entry(1, OtaImageState::Valid), "{context}")
                }
                OtaSlot::App1 => assert_eq!(
                    boot.entry,
                    entry(2, OtaImageState::PendingVerify),
                    "{context}"
                ),
            }
            // Retrying the activation from whatever was booted always works.
            let running = boot.slot;
            if running == OtaSlot::App0 {
                assert_eq!(
                    block_on(device.store().select_next_slot(OtaSlot::App1)),
                    Ok(2)
                );
                assert_eq!(device.boot().slot, OtaSlot::App1, "{context}");
            }
        },
    );

    // Activation of app1 with two populated copies.
    let start = otadata_with::<R>(
        entry(3, OtaImageState::Valid),
        entry(2, OtaImageState::Valid),
    );
    replays += replay(
        &start,
        both,
        Op::Select(OtaSlot::App1),
        |_, boot, context| {
            let expected = match boot.slot {
                OtaSlot::App0 => entry(3, OtaImageState::Valid),
                OtaSlot::App1 => entry(4, OtaImageState::PendingVerify),
            };
            assert_eq!(boot.entry, expected, "{context}");
        },
    );

    // Confirmation of the pending app1: confirmed, or (cut before the new
    // copy landed) rolled back to app0, which still boots.
    let start = otadata_with::<R>(
        entry(1, OtaImageState::Valid),
        entry(2, OtaImageState::PendingVerify),
    );
    replays += replay(
        &start,
        both,
        Op::MarkValid(OtaSlot::App1),
        |device, boot, context| {
            match boot.slot {
                OtaSlot::App1 => {
                    assert_eq!(boot.entry, entry(2, OtaImageState::Valid), "{context}")
                }
                OtaSlot::App0 => {
                    assert_eq!(boot.entry, entry(1, OtaImageState::Valid), "{context}");
                    // The update can be activated again (seq 2 if the copy was
                    // erased, 4 above the aborted seq 2 otherwise).
                    let seq = block_on(device.store().select_next_slot(OtaSlot::App1)).unwrap();
                    assert!(seq == 2 || seq == 4, "{context}: seq {seq}");
                    assert_eq!(device.boot().slot, OtaSlot::App1, "{context}");
                }
            }
        },
    );

    // Forced rollback of a pending app0 to app1: always app1.
    let start = otadata_with::<R>(
        entry(3, OtaImageState::PendingVerify),
        entry(2, OtaImageState::Valid),
    );
    replays += replay(
        &start,
        both,
        Op::Rollback(OtaSlot::App0),
        |device, boot, context| {
            assert_eq!(boot.slot, OtaSlot::App1, "{context}");
            assert_eq!(boot.entry, entry(2, OtaImageState::Valid), "{context}");
            // And it stays there.
            assert_eq!(device.boot().slot, OtaSlot::App1, "{context}");
        },
    );

    // Forced rollback of app1 with no copy behind it: the bootloader's
    // app0 fallback, always.
    let start = otadata_with::<R>(None, entry(2, OtaImageState::PendingVerify));
    replays += replay(
        &start,
        both,
        Op::Rollback(OtaSlot::App1),
        |device, boot, context| {
            assert_eq!(boot.slot, OtaSlot::App0, "{context}");
            assert_eq!(device.boot().slot, OtaSlot::App0, "{context}");
        },
    );

    // The bootloader's own promotion of a new image, cut half-way: the
    // next boot still picks a verified slot.
    let start = otadata_with::<R>(entry(1, OtaImageState::Valid), entry(2, OtaImageState::New));
    replays += replay(&start, both, Op::Boot, |device, boot, context| {
        // Cut before the promotion: this boot promotes it. Cut after it: the
        // image never ran, so this boot aborts it. Torn: the copy is gone.
        let expected = match boot.slot {
            OtaSlot::App0 => entry(1, OtaImageState::Valid),
            OtaSlot::App1 => entry(2, OtaImageState::PendingVerify),
        };
        assert_eq!(boot.entry, expected, "{context}");
        // Unconfirmed, so the next reset is back on app0.
        assert_eq!(device.boot().slot, OtaSlot::App0, "{context}");
    });
    let start = otadata_with::<R>(
        entry(1, OtaImageState::Valid),
        entry(2, OtaImageState::PendingVerify),
    );
    replays += replay(&start, both, Op::Boot, |_, boot, context| {
        // The abort was cut: it is redone, it landed, or the copy is gone;
        // app0 in every case.
        assert_eq!(
            (boot.slot, boot.entry),
            (OtaSlot::App0, entry(1, OtaImageState::Valid)),
            "{context}"
        );
    });

    replays
}

#[test]
fn a_cut_while_writing_the_image_keeps_the_running_selection() {
    let mut device = Device::<1>::factory();
    device.boot();
    let new = image(3 * SECTOR_SIZE + 123, 7);
    let digest = sha256(&new);
    let otadata_before = device.otadata.clone();

    let mut clean = device.apps.clone();
    let mut writer = OtaWriter::new(
        &mut clean,
        slot_range(OtaSlot::App1),
        OtaSlot::App0,
        OtaSlot::App1,
    )
    .unwrap();
    block_on(async {
        for piece in new.chunks(512) {
            writer.write_chunk(piece).await.unwrap();
        }
        writer.finish_and_verify(&digest).await.unwrap();
    });
    let ops = clean.mutating_ops() - device.apps.mutating_ops();

    for n in 1..=ops {
        for tear in Tear::ALL {
            let mut apps = device.apps.clone();
            apps.fail_after_ops(n, tear);
            let mut writer = OtaWriter::new(
                &mut apps,
                slot_range(OtaSlot::App1),
                OtaSlot::App0,
                OtaSlot::App1,
            )
            .unwrap();
            let result = block_on(async {
                for piece in new.chunks(512) {
                    writer.write_chunk(piece).await?;
                }
                writer.finish_and_verify(&digest).await
            });
            assert!(result.is_err(), "cut {n} {tear:?} not reported");
            apps.restore_power();
            // Never activated: the bootloader still boots app0, and the
            // download can simply start over.
            let mut probe = Device::<1> {
                otadata: otadata_before.clone(),
                apps,
                verified: [true, false],
            };
            assert_eq!(probe.boot().slot, OtaSlot::App0);
            probe.install(OtaSlot::App0, OtaSlot::App1, &new);
        }
    }
}

#[test]
fn otadata_status_after_an_update_names_the_fallback() {
    let mut device = Device::<1>::factory();
    device.boot();
    device.install(OtaSlot::App0, OtaSlot::App1, &image(4_000, 5));
    block_on(device.store().select_next_slot(OtaSlot::App1)).unwrap();
    device.boot();
    let status = block_on(device.store().inspect()).unwrap();
    let OtaStatus::Active {
        sector,
        entry,
        fallback,
    } = status
    else {
        panic!("{status:?}");
    };
    assert_eq!((sector, entry.slot()), (1, OtaSlot::App1));
    assert_eq!(fallback.map(|entry| entry.slot()), Some(OtaSlot::App0));
    assert!(status.needs_verification());
    let text = status.to_string();
    assert!(text.contains("seq 2 -> app1, PendingVerify"), "{text}");
    assert!(text.contains("fallback seq 1 -> app0, Valid"), "{text}");
}
