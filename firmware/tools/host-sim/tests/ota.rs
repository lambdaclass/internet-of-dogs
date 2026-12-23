//! Milestone 6: a dual-slot OTA update end to end over the simulators, and
//! the persistent state across watchdog and brown-out resets.
//!
//! The update path is the board's own: `collar_app::ota`'s
//! [`apply_ota_from_modem`] into an [`OtaInstaller`]. The simulated SIM7080G
//! serves the image to `GET`, and
//! [`OtaDataStore::simulate_bootloader_boot`] plays the ESP-IDF bootloader
//! (rollback enabled) on the next reset. The boot gate
//! ([`OtaDataStore::confirm_boot`]) then confirms the image or rolls it
//! back, as the board's `ota::OtaBootGate` does after the self-tests.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test-only crate: helpers outside #[test] fns must fail loudly too"
)]

use std::cell::RefCell;
use std::ops::Range;

use collar_app::ota::{
    OtaApplyError, OtaInstalled, OtaInstaller, OtaSink, OtaTarget, apply_ota_from_modem,
};
use embassy_futures::block_on;
use host_sim::deep_sleep::{Backend, Collar};
use sim7080g::sim::{SimBody, SimConfig, SimControl, SimModem, SimUart, sim_image_byte};
use sim7080g::state::StateKind;
use sim7080g::{
    CellularConfig, HttpEndpoint, Modem, ModemError, ModemSession, ModemSlot, SessionError,
    SessionSettings, TlsConfig,
};
use storage::ota::{
    BootSelection, BootVerdict, DigestCheck, OTADATA_LEN, OtaDataStore, OtaError, OtaImageState,
    OtaSlot, OtaWriter, OtaWrittenImage,
};
use storage::sha256::{DIGEST_LEN, Sha256};
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash, Tear};
use storage::{ConfigStore, ProvisioningData};
use tracker_core::{DeviceConfig, ResetCause, TrackingMode, panic_code};

/// Each simulated app slot: 64 KiB.
const SLOT_LEN: usize = 16 * SECTOR_SIZE;
type Apps = SimNorFlash<{ 2 * SLOT_LEN }>;
type Otadata = SimNorFlash<{ 2 * SECTOR_SIZE }>;
const OTADATA: Range<u32> = 0..OTADATA_LEN;

const FIRMWARE_PATH: &str = "/api/v1/firmware/collar-1.6.0.bin";
const DEVICE: [u8; 16] = [0x6d; 16];
const ENDPOINT: HttpEndpoint<'static> = HttpEndpoint {
    base_url: "https://api.internet-of-dogs.test",
    tls: TlsConfig::Tls12 {
        ca_cert_name: "ca.pem",
    },
    bearer_token: Some("ptk_ota_test"),
};

fn slot_range(slot: OtaSlot) -> Range<u32> {
    let start = u32::from(slot.index()) * SLOT_LEN as u32;
    start..start + SLOT_LEN as u32
}

fn image_sha(len: u32, seed: u32) -> [u8; DIGEST_LEN] {
    let mut hasher = Sha256::new();
    for index in 0..len as usize {
        hasher.update(&[sim_image_byte(seed, index)]);
    }
    hasher.finalize()
}

fn modem_serving(body: SimBody<'_>) -> SimModem<'_> {
    SimModem::new(SimConfig {
        http_get_body: body,
        ..SimConfig::DEFAULT
    })
}

type Slot<'a> = RefCell<ModemSlot<SimUart<'a>, SimControl<'a>>>;

fn modem_slot<'a>(sim: &'a SimModem<'a>) -> Slot<'a> {
    RefCell::new(ModemSlot::Off(Modem::new(sim.uart(), sim.control())))
}

fn session<'a>(slot: &'a Slot<'a>) -> ModemSession<'a, SimUart<'a>, SimControl<'a>> {
    ModemSession::new(
        slot,
        SessionSettings::new(DEVICE, ENDPOINT, CellularConfig::new("iot.test")),
    )
}

type Installer<'f> = OtaInstaller<&'f mut Apps, &'f mut Otadata, ()>;

/// The collar's flash: `otadata` and both app slots.
struct Flash {
    otadata: Otadata,
    apps: Apps,
}

impl Flash {
    /// Fresh from `espflash flash`: the factory image in `app0`, `otadata`
    /// erased.
    fn factory() -> Self {
        let mut flash = Self {
            otadata: Otadata::new(),
            apps: Apps::new(),
        };
        let mut writer = OtaWriter::new(
            &mut flash.apps,
            slot_range(OtaSlot::App0),
            OtaSlot::App1,
            OtaSlot::App0,
        )
        .unwrap();
        let factory: Vec<u8> = (0..20_000).map(|index| sim_image_byte(1, index)).collect();
        block_on(async {
            writer.write_chunk(&factory).await.unwrap();
            writer
                .finish_and_verify(&image_sha(20_000, 1))
                .await
                .unwrap();
        });
        flash
    }

    fn store(&mut self) -> OtaDataStore<&mut Otadata> {
        OtaDataStore::new(&mut self.otadata, OTADATA).unwrap()
    }

    /// A reset: the bootloader picks (and updates) the slot.
    fn boot(&mut self) -> BootSelection {
        block_on(self.store().simulate_bootloader_boot()).unwrap()
    }

    /// The board's installer for the slot `running` is not.
    fn installer(&mut self, running: OtaSlot) -> Installer<'_> {
        let target = OtaTarget {
            app_flash: &mut self.apps,
            app_range: slot_range(running.other()),
            otadata: OtaDataStore::new(&mut self.otadata, OTADATA).unwrap(),
            running,
        };
        OtaInstaller::new(target, ()).unwrap()
    }

    /// Downloads, verifies and activates the image, as the board does.
    fn apply_update(
        &mut self,
        session: &ModemSession<'_, SimUart<'_>, SimControl<'_>>,
        running: OtaSlot,
        sha256: &[u8; DIGEST_LEN],
    ) -> Result<OtaInstalled, OtaApplyError> {
        let mut sink = self.installer(running);
        block_on(apply_ota_from_modem(
            session,
            FIRMWARE_PATH,
            sha256,
            &mut sink,
        ))
    }

    fn slot_bytes(&self, slot: OtaSlot, len: usize) -> &[u8] {
        let start = slot_range(slot).start as usize;
        &self.apps.image()[start..start + len]
    }
}

fn state_of(boot: &BootSelection) -> Option<OtaImageState> {
    boot.entry.and_then(|entry| entry.state())
}

#[test]
fn an_update_is_downloaded_verified_activated_and_confirmed() {
    let mut flash = Flash::factory();
    assert_eq!(flash.boot().slot, OtaSlot::App0);

    // A 40 000-byte image: 79 `AT+SHREAD` blocks, binary, AT framing inside.
    let sim = modem_serving(SimBody::Image {
        len: 40_000,
        seed: 6,
    });
    let slot = modem_slot(&sim);
    let session = session(&slot);
    let sha = image_sha(40_000, 6);
    assert_eq!(
        flash.apply_update(&session, OtaSlot::App0, &sha),
        Ok(OtaInstalled {
            slot: OtaSlot::App1,
            len: 40_000,
            seq: 2
        })
    );
    let expected: Vec<u8> = (0..40_000).map(|index| sim_image_byte(6, index)).collect();
    assert!(flash.slot_bytes(OtaSlot::App1, 40_000) == expected.as_slice());
    // The modem is back to Idle, detached, after the download.
    assert_eq!(
        slot.borrow().state(),
        Some(StateKind::Idle),
        "modem left idle"
    );
    assert!(!sim.snapshot().pdp_active);
    assert_eq!(sim.stats().http_get_bytes, 40_000);

    // Reset: the bootloader boots the new image, pending verification.
    let boot = flash.boot();
    assert_eq!(
        (boot.slot, state_of(&boot)),
        (OtaSlot::App1, Some(OtaImageState::PendingVerify))
    );
    // Until it is confirmed, app0 is the rollback image: no update may
    // overwrite it, and nothing is downloaded.
    let factory: Vec<u8> = (0..20_000).map(|index| sim_image_byte(1, index)).collect();
    assert_eq!(
        flash.apply_update(&session, OtaSlot::App1, &sha),
        Err(OtaApplyError::Ota(OtaError::RunningUnconfirmed(
            OtaSlot::App1
        )))
    );
    assert!(flash.slot_bytes(OtaSlot::App0, 20_000) == factory.as_slice());
    assert_eq!(sim.stats().http_get_bytes, 40_000);
    // The health gates pass: confirmed, and it stays.
    assert_eq!(
        block_on(flash.store().confirm_boot(OtaSlot::App1, true)),
        Ok(BootVerdict::MarkedValid)
    );
    for _ in 0..3 {
        let boot = flash.boot();
        assert_eq!(
            (boot.slot, state_of(&boot)),
            (OtaSlot::App1, Some(OtaImageState::Valid))
        );
    }
    // A confirmed image is never rolled back by a later failing gate.
    assert_eq!(
        block_on(flash.store().confirm_boot(OtaSlot::App1, false)),
        Ok(BootVerdict::NothingPending)
    );
}

#[test]
fn a_failed_health_gate_rolls_back_to_the_previous_image() {
    let mut flash = Flash::factory();
    flash.boot();
    let sim = modem_serving(SimBody::Image {
        len: 12_345,
        seed: 2,
    });
    let slot = modem_slot(&sim);
    let session = session(&slot);
    flash
        .apply_update(&session, OtaSlot::App0, &image_sha(12_345, 2))
        .unwrap();
    assert_eq!(flash.boot().slot, OtaSlot::App1);

    // `bench-ota-rollback-test`, or a self-test that fails on the new image.
    assert_eq!(
        block_on(flash.store().confirm_boot(OtaSlot::App1, false)),
        Ok(BootVerdict::RolledBack(OtaSlot::App0))
    );
    let boot = flash.boot();
    assert_eq!(
        (boot.slot, state_of(&boot)),
        (OtaSlot::App0, Some(OtaImageState::Valid))
    );

    // The next update goes to app1 again, above the rejected sequence.
    let installed = flash
        .apply_update(&session, OtaSlot::App0, &image_sha(12_345, 2))
        .unwrap();
    assert_eq!(installed.seq, 4);
    assert_eq!(flash.boot().slot, OtaSlot::App1);
}

#[test]
fn an_image_that_hangs_before_its_gate_is_rolled_back_after_the_watchdog_reset() {
    let mut collar = Collar::new();
    let mut flash = Flash::factory();
    collar.chip.boot();
    flash.boot();
    let sim = modem_serving(SimBody::Image {
        len: 9_000,
        seed: 3,
    });
    let slot = modem_slot(&sim);
    let session = session(&slot);
    flash
        .apply_update(&session, OtaSlot::App0, &image_sha(9_000, 3))
        .unwrap();

    // The new image boots, then hangs before its health gate: the phase
    // watchdog resets the chip.
    assert_eq!(flash.boot().slot, OtaSlot::App1);
    collar.chip.hang_until_watchdog(45);
    let boot = collar.chip.boot();
    assert_eq!(boot.cause, ResetCause::Watchdog);
    assert_eq!(boot.effects.hw_fault_recorded, Some(panic_code::WDT_RESET));
    // The bootloader aborts the unconfirmed image: back on app0.
    let selection = flash.boot();
    assert_eq!(selection.slot, OtaSlot::App0);
    let entries = block_on(flash.store().read_entries()).unwrap();
    assert_eq!(entries[1].state(), Some(OtaImageState::Aborted));
}

#[test]
fn bad_downloads_never_touch_otadata() {
    let len = 10_000;
    let good = image_sha(len, 5);
    let mut wrong = good;
    wrong[31] ^= 1;
    let image = SimBody::Image { len, seed: 5 };
    let cases: [(&str, SimConfig, [u8; DIGEST_LEN], OtaApplyError); 6] = [
        (
            "byte corrupted in transit",
            SimConfig {
                http_get_body: image,
                get_corrupt_at: Some(4_321),
                ..SimConfig::DEFAULT
            },
            good,
            OtaApplyError::Ota(OtaError::DigestMismatch(DigestCheck::Stream)),
        ),
        (
            "wrong expected SHA-256",
            SimConfig {
                http_get_body: image,
                ..SimConfig::DEFAULT
            },
            wrong,
            OtaApplyError::Ota(OtaError::DigestMismatch(DigestCheck::Stream)),
        ),
        (
            "not an ESP image",
            SimConfig {
                http_get_body: SimBody::Static(b"<html>502 Bad Gateway</html>"),
                ..SimConfig::DEFAULT
            },
            good,
            OtaApplyError::Ota(OtaError::BadImageMagic(b'<')),
        ),
        (
            "larger than the slot",
            SimConfig {
                http_get_body: SimBody::Image {
                    len: SLOT_LEN as u32 + 1,
                    seed: 5,
                },
                ..SimConfig::DEFAULT
            },
            good,
            OtaApplyError::Session(SessionError::Modem(ModemError::BodyTooLarge {
                len: SLOT_LEN + 1,
                max: SLOT_LEN,
            })),
        ),
        (
            "PDP context dropped mid-download",
            SimConfig {
                http_get_body: image,
                get_drop_pdp_at: Some(6_000),
                ..SimConfig::DEFAULT
            },
            good,
            OtaApplyError::Session(SessionError::Modem(ModemError::PdpDeactivated)),
        ),
        (
            "no such image",
            SimConfig {
                http_get_status: 404,
                ..SimConfig::DEFAULT
            },
            good,
            OtaApplyError::Status(404),
        ),
    ];
    for (what, config, sha, expected) in cases {
        let mut flash = Flash::factory();
        flash.boot();
        let otadata = *flash.otadata.image();
        let ops = flash.otadata.mutating_ops();
        let sim = SimModem::new(config);
        let slot = modem_slot(&sim);
        let session = session(&slot);
        assert_eq!(
            flash.apply_update(&session, OtaSlot::App0, &sha).err(),
            Some(expected),
            "{what}"
        );
        assert_eq!(flash.otadata.image(), &otadata, "{what}");
        assert_eq!(flash.otadata.mutating_ops(), ops, "{what}");
        assert_eq!(flash.boot().slot, OtaSlot::App0, "{what}");
        assert_eq!(slot.borrow().state(), Some(StateKind::Idle), "{what}");
    }
}

/// The board's installer, over a flash where a weak cell loses a bit once
/// the image is programmed.
struct WeakCell<'f>(Installer<'f>);

impl OtaSink for WeakCell<'_> {
    fn slot(&self) -> OtaSlot {
        self.0.slot()
    }

    async fn prepare(&mut self) -> Result<u32, OtaError> {
        self.0.prepare().await
    }

    async fn write_block(&mut self, block: &[u8]) -> Result<(), OtaError> {
        self.0.write_block(block).await
    }

    async fn verify(&mut self, sha256: &[u8; DIGEST_LEN]) -> Result<OtaWrittenImage, OtaError> {
        self.0.app_flash_mut().image_mut()[SLOT_LEN + 2_048] ^= 0x08;
        self.0.verify(sha256).await
    }

    async fn activate(&mut self) -> Result<u32, OtaError> {
        self.0.activate().await
    }
}

#[test]
fn a_bit_flipped_in_flash_fails_the_read_back() {
    let mut flash = Flash::factory();
    flash.boot();
    let otadata = *flash.otadata.image();
    let sim = modem_serving(SimBody::Image {
        len: 5_000,
        seed: 9,
    });
    let slot = modem_slot(&sim);
    let session = session(&slot);
    let mut sink = WeakCell(flash.installer(OtaSlot::App0));
    assert_eq!(
        block_on(apply_ota_from_modem(
            &session,
            FIRMWARE_PATH,
            &image_sha(5_000, 9),
            &mut sink
        )),
        Err(OtaApplyError::Ota(OtaError::DigestMismatch(
            DigestCheck::Readback
        )))
    );
    assert_eq!(sim.stats().http_get_bytes, 5_000);
    assert_eq!(flash.otadata.image(), &otadata);
}

#[test]
fn an_unusable_slot_is_refused_before_any_flash_access() {
    let mut flash = Flash::factory();
    flash.boot();
    let reads = (flash.apps.stats().reads, flash.otadata.stats().reads);
    let target = OtaTarget {
        app_flash: &mut flash.apps,
        app_range: 0..100,
        otadata: OtaDataStore::new(&mut flash.otadata, OTADATA).unwrap(),
        running: OtaSlot::App0,
    };
    assert_eq!(
        OtaInstaller::new(target, ()).err(),
        Some(OtaError::InvalidRegion)
    );
    assert_eq!(
        (flash.apps.stats().reads, flash.otadata.stats().reads),
        reads
    );
}

#[test]
fn watchdog_and_brownout_resets_keep_rtc_state_queue_and_config() {
    let mut collar = Collar::new();
    let mut config_flash = SimNorFlash::<{ 4 * SECTOR_SIZE }>::new();
    let config_range = 0..(4 * SECTOR_SIZE) as u32;
    let saved_config = DeviceConfig {
        config_version: 7,
        tracking_mode: TrackingMode::Live,
        device_id: DEVICE,
        ..DeviceConfig::DEFAULT
    };
    let provisioning = ProvisioningData::new(
        DEVICE,
        "ptk_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "https://api.internet-of-dogs.test",
        "iot.test",
        "ca.pem",
    )
    .unwrap();
    {
        let mut store = ConfigStore::new(&mut config_flash, config_range.clone()).unwrap();
        block_on(store.save(&saved_config)).unwrap();
        block_on(store.save_provisioning(&provisioning)).unwrap();
    }

    // Two wakes with the backend down: the fixes stay queued.
    for _ in 0..2 {
        let boot = collar.chip.boot();
        let run = collar.wake(&boot, Backend::Down).unwrap();
        collar.chip.deep_sleep(
            &run.state,
            run.summary.next_sleep_s,
            host_sim::deep_sleep::WakeSource::Timer,
        );
    }
    let queued = collar.queue_len().unwrap();
    assert!(queued >= 2, "{queued} fixes queued");

    for (cause, code) in [
        (ResetCause::Watchdog, panic_code::WDT_RESET),
        (ResetCause::Brownout, panic_code::BROWNOUT_RESET),
    ] {
        let before = collar.chip.boot();
        let run = collar.wake(&before, Backend::Down).unwrap();
        let queued = collar.queue_len().unwrap();
        // The fault strikes mid-wake, before the state is saved for sleep.
        match cause {
            ResetCause::Watchdog => collar.chip.hang_until_watchdog(45),
            _ => collar.chip.brownout(3),
        }
        let after = collar.chip.boot();
        assert_eq!(after.cause, cause);
        assert!(after.restored, "{cause:?}: RTC state survived");
        assert_eq!(after.effects.hw_fault_recorded, Some(code), "{cause:?}");
        assert_eq!(after.state.last_panic_code, code, "{cause:?}");
        // The state the last sleep saved survives (not the defaults); the
        // hung wake's own increment was never saved, as nothing is.
        assert!(before.state.boot_count > 0);
        assert_eq!(after.state.boot_count, before.state.boot_count, "{cause:?}");
        assert!(!after.boot_looping);
        // The wake's fixes are in flash, not in RAM: all still queued.
        assert_eq!(collar.queue_len().unwrap(), queued, "{cause:?}");
        assert!(run.summary.next_sleep_s > 0);

        // The collar carries on: a wake, then a normal deep sleep.
        let run = collar.wake(&after, Backend::Down).unwrap();
        collar.chip.deep_sleep(
            &run.state,
            run.summary.next_sleep_s,
            host_sim::deep_sleep::WakeSource::Timer,
        );
    }

    // The config partition was never touched by any of it.
    let mut store = ConfigStore::new(&mut config_flash, config_range).unwrap();
    assert_eq!(block_on(store.load()), Ok(Some(saved_config)));
    assert_eq!(block_on(store.load_provisioning()), Ok(Some(provisioning)));
}

#[test]
fn a_brownout_torn_into_a_queue_write_keeps_the_queued_fixes() {
    for tear in Tear::ALL {
        let mut collar = Collar::new();
        let boot = collar.chip.boot();
        let run = collar.wake(&boot, Backend::Down).unwrap();
        collar.chip.deep_sleep(
            &run.state,
            run.summary.next_sleep_s,
            host_sim::deep_sleep::WakeSource::Timer,
        );
        let queued = collar.queue_len().unwrap();
        assert!(queued >= 1);

        // The supply collapses during the next wake's first flash write.
        let boot = collar.chip.boot();
        collar.queue_flash_mut().fail_after_ops(1, tear);
        let _ = collar.wake(&boot, Backend::Down);
        collar.queue_flash_mut().restore_power();
        collar.chip.brownout(1);
        let after = collar.chip.boot();
        assert_eq!(after.cause, ResetCause::Brownout);
        assert_eq!(
            after.effects.hw_fault_recorded,
            Some(panic_code::BROWNOUT_RESET)
        );
        // Every fix queued before the torn write is still there; the torn
        // record (if any) is complete or gone, never a wedge.
        let len = collar.queue_len().unwrap();
        assert!(len == queued || len == queued + 1, "{tear:?}: {len}");
        // And the queue keeps working.
        let run = collar.wake(&after, Backend::Up).unwrap();
        assert_eq!(
            run.summary.flush.status,
            tracker_core::cycle::FlushStatus::Drained,
            "{tear:?}"
        );
        assert_eq!(collar.queue_len().unwrap(), 0);
    }
}
