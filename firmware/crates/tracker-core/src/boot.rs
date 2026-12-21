//! Boot-time bookkeeping around deep sleep.
//!
//! Next to the [`RtcState`] image, the board keeps a small [`SleepMeta`]
//! record in RTC slow memory: what the last sleep planned, when it started
//! on the RTC timer, and two flags. On every boot it decodes both, reduces
//! the chip's reset reason to a [`ResetCause`], and calls
//! [`RtcState::apply_boot`]:
//!
//! - **Deep-sleep wake** with a restored state and a sleep that was really
//!   entered: the sleep is measured on the RTC timer (which keeps counting
//!   through deep sleep and every reset except power-on) and
//!   [`RtcState::reconcile_sleep`] replaces the projected clock with it. An
//!   early wake (button, charger, PMU interrupt) therefore cannot make an
//!   upload backoff or a boot-loop window expire ahead of real time.
//! - **Watchdog or brown-out reset** that no panic announced
//!   ([`SleepMeta::panic_recorded`] unset): it is counted like a panic, so a
//!   hang loop or a battery that collapses under modem load trips the
//!   boot-loop breaker too.
//!
//! The same functions run on the host (`tools/host-sim`, the tests below)
//! over byte images, so the board's boot path is tested without hardware.
//!
//! [`SleepMeta`] wire layout ([`SleepMeta::ENCODED_LEN`] bytes,
//! little-endian):
//!
//! | Offset | Size | Field                                              |
//! | ------ | ---- | -------------------------------------------------- |
//! | 0      | 4    | magic [`SLEEP_META_MAGIC`]                         |
//! | 4      | 1    | version [`SLEEP_META_VERSION`]                     |
//! | 5      | 4    | `planned_sleep_s`                                  |
//! | 9      | 4    | `pre_sleep_rtc_s` (RTC timer, s since power-up)    |
//! | 13     | 1    | flags: bit 0 `panic_recorded`, bit 1 `deep_sleep_entered`; bits 2-7 zero |
//! | 14     | 4    | IEEE CRC32 of bytes `0..14`                        |

use crate::rtc_state::{RtcState, RtcStateError, crc32, panic_code};
use crate::wire::{ByteReader, ByteWriter};

/// Magic opening an encoded [`SleepMeta`] (`"PTSM"`: sleep metadata, `PT`
/// from the project's former name `pet-tracker`; unchanged for wire
/// compatibility).
pub const SLEEP_META_MAGIC: [u8; 4] = *b"PTSM";

/// [`SleepMeta`] layout version. Bump on any change to the wire layout.
pub const SLEEP_META_VERSION: u8 = 1;

const FLAG_PANIC_RECORDED: u8 = 1 << 0;
const FLAG_DEEP_SLEEP_ENTERED: u8 = 1 << 1;
const FLAGS_KNOWN: u8 = FLAG_PANIC_RECORDED | FLAG_DEEP_SLEEP_ENTERED;

/// What the previous run left for the next boot, besides the [`RtcState`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SleepMeta {
    /// Seconds the last deep sleep was armed for.
    pub planned_sleep_s: u32,
    /// RTC timer (seconds since power-up) when that sleep was entered.
    pub pre_sleep_rtc_s: u32,
    /// The panic handler already counted the reset that follows (so a
    /// watchdog reset after it is not counted twice).
    pub panic_recorded: bool,
    /// The board saved this record right before `sleep_deep`: a deep-sleep
    /// wake that finds it set can measure the sleep.
    pub deep_sleep_entered: bool,
}

impl SleepMeta {
    /// Size of the encoded form in bytes.
    pub const ENCODED_LEN: usize = 18;

    /// No sleep planned, no flag set.
    pub const EMPTY: Self = Self {
        planned_sleep_s: 0,
        pre_sleep_rtc_s: 0,
        panic_recorded: false,
        deep_sleep_entered: false,
    };

    /// The record the board saves right before entering deep sleep.
    #[must_use]
    pub const fn before_sleep(planned_sleep_s: u32, pre_sleep_rtc_s: u32) -> Self {
        Self {
            planned_sleep_s,
            pre_sleep_rtc_s,
            panic_recorded: false,
            deep_sleep_entered: true,
        }
    }

    /// The same record with both flags cleared. The boot path writes this
    /// back after reading the record, so a stale flag can never classify a
    /// later reset.
    #[must_use]
    pub const fn cleared(self) -> Self {
        Self {
            panic_recorded: false,
            deep_sleep_entered: false,
            ..self
        }
    }

    /// Serialises the record (see the module docs for the layout).
    #[must_use]
    pub fn encode(&self) -> [u8; Self::ENCODED_LEN] {
        let mut out = [0_u8; Self::ENCODED_LEN];
        let mut writer = ByteWriter::new(&mut out);
        writer.put(&SLEEP_META_MAGIC);
        writer.put_u8(SLEEP_META_VERSION);
        writer.put_u32(self.planned_sleep_s);
        writer.put_u32(self.pre_sleep_rtc_s);
        let mut flags = 0;
        if self.panic_recorded {
            flags |= FLAG_PANIC_RECORDED;
        }
        if self.deep_sleep_entered {
            flags |= FLAG_DEEP_SLEEP_ENTERED;
        }
        writer.put_u8(flags);
        // The fields fill exactly `ENCODED_LEN - 4` bytes (checked by the
        // layout test); the CRC covers them and takes the rest.
        let _ = writer.finish();
        if let Some((body, tail)) = out.split_last_chunk_mut::<4>() {
            *tail = crc32(body).to_le_bytes();
        }
        out
    }

    /// Parses and validates an encoded record.
    ///
    /// # Errors
    ///
    /// [`RtcStateError::BadMagic`], [`RtcStateError::CrcMismatch`],
    /// [`RtcStateError::UnsupportedVersion`], or
    /// [`RtcStateError::InvalidField`] for reserved flag bits behind a valid
    /// CRC.
    pub fn decode(bytes: &[u8; Self::ENCODED_LEN]) -> Result<Self, RtcStateError> {
        let Some((body, stored_crc)) = bytes.split_last_chunk::<4>() else {
            return Err(RtcStateError::InvalidField("length"));
        };
        if body.first_chunk::<4>() != Some(&SLEEP_META_MAGIC) {
            return Err(RtcStateError::BadMagic);
        }
        let stored = u32::from_le_bytes(*stored_crc);
        let computed = crc32(body);
        if stored != computed {
            return Err(RtcStateError::CrcMismatch { stored, computed });
        }

        let mut reader = ByteReader::new(body);
        let field = |name| RtcStateError::InvalidField(name);
        let _magic = reader.take::<4>().ok_or(field("magic"))?;
        let version = reader.u8().ok_or(field("version"))?;
        if version != SLEEP_META_VERSION {
            return Err(RtcStateError::UnsupportedVersion(version));
        }
        let planned_sleep_s = reader.u32().ok_or(field("planned_sleep_s"))?;
        let pre_sleep_rtc_s = reader.u32().ok_or(field("pre_sleep_rtc_s"))?;
        let flags = reader.u8().ok_or(field("flags"))?;
        if flags & !FLAGS_KNOWN != 0 {
            return Err(field("flags"));
        }
        if !reader.is_empty() {
            return Err(field("trailing bytes"));
        }
        Ok(Self {
            planned_sleep_s,
            pre_sleep_rtc_s,
            panic_recorded: flags & FLAG_PANIC_RECORDED != 0,
            deep_sleep_entered: flags & FLAG_DEEP_SLEEP_ENTERED != 0,
        })
    }
}

impl Default for SleepMeta {
    fn default() -> Self {
        Self::EMPTY
    }
}

/// Why the chip started, reduced to what the RTC bookkeeping needs. The
/// board maps the ESP32-S3 reset reason onto it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ResetCause {
    /// Power-on: RTC memory holds garbage (some chips also report
    /// brown-outs this way, in which case the images may still decode).
    PowerOn,
    /// The timer or a wake pin ended a deep sleep.
    DeepSleepWake,
    /// A software reset; the panic handler resets this way.
    Software,
    /// A hardware watchdog (main or RTC watchdog, super watchdog).
    Watchdog,
    /// The supply browned out.
    Brownout,
    /// Anything else (USB/JTAG reset, clock or power glitch, eFuse error).
    Other,
}

impl ResetCause {
    /// The [`panic_code`] recorded for an unannounced reset of this kind, or
    /// `None` if this kind is not a fault.
    #[must_use]
    pub const fn fault_code(self) -> Option<u16> {
        match self {
            Self::Watchdog => Some(panic_code::WDT_RESET),
            Self::Brownout => Some(panic_code::BROWNOUT_RESET),
            Self::PowerOn | Self::DeepSleepWake | Self::Software | Self::Other => None,
        }
    }
}

/// What [`RtcState::apply_boot`] changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct BootEffects {
    /// `(planned, actual)` seconds of the deep sleep that just ended, when
    /// it was measured and reconciled.
    pub reconciled_sleep: Option<(u32, u32)>,
    /// The [`panic_code`] recorded for an unannounced watchdog or
    /// brown-out reset.
    pub hw_fault_recorded: Option<u16>,
}

impl RtcState {
    /// Applies what the boot path learned to a freshly decoded state (see
    /// the module docs).
    ///
    /// - `restored`: the state decoded from RTC memory (`false` after a
    ///   fallback to [`RtcState::DEFAULT`], whose clock has nothing to
    ///   reconcile);
    /// - `meta`: the [`SleepMeta`] record, if it decoded;
    /// - `cause`: the reset cause;
    /// - `rtc_now_s`: the RTC timer now, seconds since power-up.
    pub fn apply_boot(
        &mut self,
        restored: bool,
        meta: Option<SleepMeta>,
        cause: ResetCause,
        rtc_now_s: u32,
    ) -> BootEffects {
        let mut effects = BootEffects::default();
        if cause == ResetCause::DeepSleepWake
            && restored
            && let Some(meta) = meta
            && meta.deep_sleep_entered
        {
            let actual_sleep_s = rtc_now_s.saturating_sub(meta.pre_sleep_rtc_s);
            self.reconcile_sleep(meta.planned_sleep_s, actual_sleep_s);
            effects.reconciled_sleep = Some((meta.planned_sleep_s, actual_sleep_s));
        }
        let announced = meta.is_some_and(|meta| meta.panic_recorded);
        if let Some(code) = cause.fault_code()
            && !announced
        {
            self.record_panic(self.monotonic_secs, code);
            effects.hw_fault_recorded = Some(code);
        }
        effects
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backoff::BackoffState;
    use crate::rtc_state::BOOT_LOOP_SLEEP_S;

    fn sample() -> SleepMeta {
        SleepMeta {
            planned_sleep_s: 0x0102_0304,
            pre_sleep_rtc_s: 86_400,
            panic_recorded: true,
            deep_sleep_entered: true,
        }
    }

    #[test]
    fn wire_layout_is_stable() {
        let encoded = sample().encode();
        assert_eq!(&encoded[..4], b"PTSM");
        assert_eq!(encoded[4], SLEEP_META_VERSION);
        assert_eq!(encoded[5..9], 0x0102_0304_u32.to_le_bytes());
        assert_eq!(encoded[9..13], 86_400_u32.to_le_bytes());
        assert_eq!(encoded[13], 0b11);
        assert_eq!(encoded[14..], crc32(&encoded[..14]).to_le_bytes());
    }

    #[test]
    fn round_trips_every_flag_combination() {
        for panic_recorded in [false, true] {
            for deep_sleep_entered in [false, true] {
                let meta = SleepMeta {
                    panic_recorded,
                    deep_sleep_entered,
                    ..sample()
                };
                assert_eq!(SleepMeta::decode(&meta.encode()), Ok(meta));
            }
        }
        assert_eq!(
            SleepMeta::decode(&SleepMeta::EMPTY.encode()),
            Ok(SleepMeta::EMPTY)
        );
    }

    #[test]
    fn every_single_bit_flip_is_detected() {
        let encoded = sample().encode();
        for index in 0..SleepMeta::ENCODED_LEN {
            for bit in 0..8 {
                let mut corrupted = encoded;
                corrupted[index] ^= 1 << bit;
                assert!(
                    SleepMeta::decode(&corrupted).is_err(),
                    "flip of byte {index} bit {bit} went unnoticed"
                );
            }
        }
    }

    #[test]
    fn garbage_and_foreign_images_are_rejected() {
        for fill in [0x00, 0xFF, 0xA5] {
            assert!(SleepMeta::decode(&[fill; SleepMeta::ENCODED_LEN]).is_err());
        }
        // An RTC state image is not a sleep record.
        let mut foreign = [0_u8; SleepMeta::ENCODED_LEN];
        foreign.copy_from_slice(&RtcState::DEFAULT.encode()[..SleepMeta::ENCODED_LEN]);
        assert_eq!(SleepMeta::decode(&foreign), Err(RtcStateError::BadMagic));
    }

    fn resign(mut bytes: [u8; SleepMeta::ENCODED_LEN]) -> [u8; SleepMeta::ENCODED_LEN] {
        let crc = crc32(&bytes[..14]);
        bytes[14..].copy_from_slice(&crc.to_le_bytes());
        bytes
    }

    #[test]
    fn crc_valid_but_invalid_fields_are_rejected() {
        let mut version = sample().encode();
        version[4] = 2;
        assert_eq!(
            SleepMeta::decode(&resign(version)),
            Err(RtcStateError::UnsupportedVersion(2))
        );
        for reserved in 2..8 {
            let mut flags = sample().encode();
            flags[13] |= 1 << reserved;
            assert_eq!(
                SleepMeta::decode(&resign(flags)),
                Err(RtcStateError::InvalidField("flags"))
            );
        }
    }

    #[test]
    fn cleared_keeps_the_timing_and_drops_the_flags() {
        let cleared = sample().cleared();
        assert_eq!(cleared.planned_sleep_s, sample().planned_sleep_s);
        assert_eq!(cleared.pre_sleep_rtc_s, sample().pre_sleep_rtc_s);
        assert!(!cleared.panic_recorded && !cleared.deep_sleep_entered);
        let before = SleepMeta::before_sleep(300, 1_000);
        assert!(before.deep_sleep_entered && !before.panic_recorded);
    }

    #[test]
    fn only_watchdog_and_brownout_are_faults() {
        assert_eq!(
            ResetCause::Watchdog.fault_code(),
            Some(panic_code::WDT_RESET)
        );
        assert_eq!(
            ResetCause::Brownout.fault_code(),
            Some(panic_code::BROWNOUT_RESET)
        );
        for cause in [
            ResetCause::PowerOn,
            ResetCause::DeepSleepWake,
            ResetCause::Software,
            ResetCause::Other,
        ] {
            assert_eq!(cause.fault_code(), None, "{cause:?}");
        }
    }

    /// The state and record the board leaves when it sleeps: a wake that
    /// ended at monotonic 10_000 and RTC 5_000, with `planned` s projected.
    fn asleep(planned: u32) -> (RtcState, SleepMeta) {
        let state = RtcState {
            monotonic_secs: 10_000 + planned,
            ..RtcState::DEFAULT
        };
        (state, SleepMeta::before_sleep(planned, 5_000))
    }

    #[test]
    fn deep_sleep_wake_reconciles_the_measured_sleep() {
        let (mut state, meta) = asleep(300);
        let effects = state.apply_boot(true, Some(meta), ResetCause::DeepSleepWake, 5_012);
        assert_eq!(effects.reconciled_sleep, Some((300, 12)));
        assert_eq!(effects.hw_fault_recorded, None);
        assert_eq!(state.monotonic_secs, 10_012);

        let (mut state, meta) = asleep(300);
        state.apply_boot(true, Some(meta), ResetCause::DeepSleepWake, 5_301);
        assert_eq!(state.monotonic_secs, 10_301, "slow-clock overrun");
    }

    #[test]
    fn nothing_is_reconciled_without_a_trustworthy_sleep() {
        for (restored, meta, cause) in [
            // A fallback state has no projection to correct.
            (false, Some(asleep(300).1), ResetCause::DeepSleepWake),
            // No record, or a record of a sleep that was never entered.
            (true, None, ResetCause::DeepSleepWake),
            (
                true,
                Some(asleep(300).1.cleared()),
                ResetCause::DeepSleepWake,
            ),
            // Not a deep-sleep wake.
            (true, Some(asleep(300).1), ResetCause::Software),
            (true, Some(asleep(300).1), ResetCause::PowerOn),
        ] {
            let (mut state, _) = asleep(300);
            let effects = state.apply_boot(restored, meta, cause, 5_010);
            assert_eq!(
                effects.reconciled_sleep, None,
                "{restored} {meta:?} {cause:?}"
            );
            assert_eq!(state.monotonic_secs, 10_300);
        }
    }

    #[test]
    fn rtc_timer_behind_the_record_counts_as_an_immediate_wake() {
        let (mut state, meta) = asleep(300);
        let effects = state.apply_boot(true, Some(meta), ResetCause::DeepSleepWake, 4_000);
        assert_eq!(effects.reconciled_sleep, Some((300, 0)));
        assert_eq!(state.monotonic_secs, 10_000);
    }

    #[test]
    fn unannounced_watchdog_and_brownout_resets_count_as_panics() {
        for cause in [ResetCause::Watchdog, ResetCause::Brownout] {
            let (mut state, meta) = asleep(300);
            let effects = state.apply_boot(true, Some(meta.cleared()), cause, 0);
            assert_eq!(effects.hw_fault_recorded, cause.fault_code());
            assert_eq!(state.panic_count_window, 1);
            assert_eq!(Some(state.last_panic_code), cause.fault_code());
            assert_eq!(state.panic_window_start_s, state.monotonic_secs);

            // Without any record (RTC memory lost) it still counts.
            let mut state = RtcState::DEFAULT;
            assert!(
                state
                    .apply_boot(false, None, cause, 0)
                    .hw_fault_recorded
                    .is_some()
            );
        }
    }

    #[test]
    fn a_reset_the_panic_handler_announced_is_not_counted_twice() {
        let mut state = RtcState::DEFAULT;
        state.record_panic_at_uptime(3, 0x4242);
        let announced = SleepMeta {
            panic_recorded: true,
            ..SleepMeta::EMPTY
        };
        for cause in [ResetCause::Software, ResetCause::Watchdog] {
            let mut after = state;
            let effects = after.apply_boot(true, Some(announced), cause, 0);
            assert_eq!(effects, BootEffects::default());
            assert_eq!(after, state);
        }
    }

    #[test]
    fn three_watchdog_resets_trip_the_breaker_and_the_cooldown_clears_it() {
        let mut state = RtcState {
            monotonic_secs: 7_000,
            backoff: BackoffState::IDLE,
            ..RtcState::DEFAULT
        };
        for _ in 0..3 {
            state.apply_boot(true, Some(SleepMeta::EMPTY), ResetCause::Watchdog, 0);
        }
        assert!(state.is_boot_looping(state.monotonic_secs));
        assert_eq!(state.last_panic_code, panic_code::WDT_RESET);
        assert_eq!(state.begin_boot_loop_cooldown(), BOOT_LOOP_SLEEP_S);
        // The cooldown sleep ends on time.
        let pre_sleep_rtc_s = 100;
        let meta = SleepMeta::before_sleep(BOOT_LOOP_SLEEP_S, pre_sleep_rtc_s);
        let effects = state.apply_boot(
            true,
            Some(meta),
            ResetCause::DeepSleepWake,
            pre_sleep_rtc_s + BOOT_LOOP_SLEEP_S,
        );
        assert_eq!(effects.reconciled_sleep, Some((900, 900)));
        assert!(!state.is_boot_looping(state.monotonic_secs));
    }
}
