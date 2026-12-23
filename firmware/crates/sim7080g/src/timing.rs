//! Timings of the modem driver on the T-SIM7080G-S3 at 115200 baud, in
//! milliseconds unless the name says otherwise.

/// Deadline of an ordinary AT command.
pub const COMMAND_TIMEOUT_MS: u32 = 5_000;

/// Deadline of one `AT` probe while synchronising.
pub const PROBE_TIMEOUT_MS: u32 = 500;

/// Pause between failed `AT` probes.
pub const PROBE_RETRY_DELAY_MS: u32 = 200;

/// `AT` probes after a PWRKEY pulse before the boot counts as failed.
pub(crate) const BOOT_SYNC_ATTEMPTS: u8 = 20;

/// Settle time after switching `DC3` on.
pub const SUPPLY_SETTLE_MS: u32 = 100;

/// PWRKEY released before the pulse.
pub const PWRKEY_RELEASE_MS: u32 = 100;

/// PWRKEY asserted (SIM7080G power-on needs >= 1 s).
pub const PWRKEY_PULSE_MS: u32 = 1_000;

/// `DC3` off time of a hard power cycle.
pub(crate) const POWER_CYCLE_OFF_MS: u32 = 2_000;

/// Wait for `NORMAL POWER DOWN` after `AT+CPOWD=1`.
pub const POWER_DOWN_TIMEOUT_MS: u32 = 5_000;

/// Grace period between `NORMAL POWER DOWN` and cutting `DC3`.
pub const POWER_DOWN_SETTLE_MS: u32 = 1_500;

/// Quiet time that ends a drain of late output.
pub(crate) const DRAIN_QUIET_MS: u32 = 50;

/// Deadline of `AT+CFUN=<fun>`: the SIM7080 manual allows up to 10 s, which
/// covers an LTE detach over a weak signal. A real SIM7080G
/// (`1951B17SIM7080`) answered `AT+CFUN=0` in 425 ms and 529 ms
/// (`docs/hardware-modem-diagnostic.md`).
pub(crate) const CFUN_TIMEOUT_MS: u32 = 10_000;

/// Deadline of `AT+SHCONN` (TCP + TLS handshake over LTE-M).
pub(crate) const HTTP_CONNECT_TIMEOUT_MS: u32 = 60_000;

/// Wait for the `+SHREQ` result after `AT+SHREQ`.
pub(crate) const HTTP_REQUEST_TIMEOUT_MS: u32 = 60_000;
