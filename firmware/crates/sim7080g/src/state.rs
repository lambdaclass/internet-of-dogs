//! Zero-sized typestate markers for the modem's power and RF state.

mod sealed {
    pub trait Sealed {}
}

/// Implemented by every modem state marker. Sealed: the set of states is
/// closed, so downstream code cannot invent a state that bypasses the RF
/// exclusivity rules.
pub trait ModemState: sealed::Sealed {
    /// Runtime mirror of this state, for logging and diagnostics.
    const KIND: StateKind;
}

/// Runtime mirror of the typestate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StateKind {
    /// Main supply on or off, but the modem is not running.
    PoweredOff,
    /// Booted and responsive to AT commands; RF idle.
    Idle,
    /// GNSS engine running; cellular unavailable.
    GnssActive,
    /// Cellular data session up; GNSS unavailable.
    CellularActive,
}

/// The modem is not running (`PWRKEY` not asserted, or powered down).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoweredOff;

/// The modem is booted with RF idle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Idle;

/// The GNSS engine owns the RF front end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GnssActive;

/// A cellular data session owns the RF front end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellularActive;

impl sealed::Sealed for PoweredOff {}
impl sealed::Sealed for Idle {}
impl sealed::Sealed for GnssActive {}
impl sealed::Sealed for CellularActive {}

/// States in which the modem is running and answers AT commands
/// ([`Idle`], [`GnssActive`], [`CellularActive`]). Operations that do not
/// depend on the RF owner (signal quality, certificate provisioning) are
/// available in all of them. Cannot be implemented outside this crate
/// (its supertrait is sealed).
pub trait Booted: ModemState {}

impl Booted for Idle {}
impl Booted for GnssActive {}
impl Booted for CellularActive {}

impl ModemState for PoweredOff {
    const KIND: StateKind = StateKind::PoweredOff;
}
impl ModemState for Idle {
    const KIND: StateKind = StateKind::Idle;
}
impl ModemState for GnssActive {
    const KIND: StateKind = StateKind::GnssActive;
}
impl ModemState for CellularActive {
    const KIND: StateKind = StateKind::CellularActive;
}
