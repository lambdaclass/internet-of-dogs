//! The [`Modem`] typestate handle.

use core::marker::PhantomData;

use crate::state::{CellularActive, GnssActive, Idle, ModemState, PoweredOff, StateKind};

/// A SIM7080G modem in state `S`, talking over transport `T` (the UART in M2).
///
/// Each transition consumes the handle and returns it in the new state, so a
/// stale handle in the old state cannot be used afterwards. The state is a
/// zero-sized marker: `Modem<T, S>` is exactly as large as `T`.
#[derive(Debug)]
pub struct Modem<T, S: ModemState> {
    transport: T,
    state: PhantomData<S>,
}

impl<T, S: ModemState> Modem<T, S> {
    /// The current state, for logging and diagnostics.
    #[must_use]
    pub const fn state(&self) -> StateKind {
        S::KIND
    }

    fn into_state<N: ModemState>(self) -> Modem<T, N> {
        Modem {
            transport: self.transport,
            state: PhantomData,
        }
    }
}

impl<T> Modem<T, PoweredOff> {
    /// Takes ownership of the transport. The modem starts powered off.
    #[must_use]
    pub const fn new(transport: T) -> Self {
        Self {
            transport,
            state: PhantomData,
        }
    }

    /// Returns the transport; only possible while the modem is off.
    #[must_use]
    pub fn release(self) -> T {
        self.transport
    }

    /// Boots the modem (M2: `PWRKEY` pulse and AT handshake).
    #[must_use]
    pub fn power_on(self) -> Modem<T, Idle> {
        self.into_state()
    }
}

impl<T> Modem<T, Idle> {
    /// Hands the RF front end to the GNSS engine (M2: `AT+CGNSPWR=1`).
    #[must_use]
    pub fn start_gnss(self) -> Modem<T, GnssActive> {
        self.into_state()
    }

    /// Hands the RF front end to LTE and opens a data session
    /// (M2: `AT+CNACT=0,1`).
    #[must_use]
    pub fn attach_cellular(self) -> Modem<T, CellularActive> {
        self.into_state()
    }

    /// Shuts the modem down (M2: `AT+CPOWD=1`).
    #[must_use]
    pub fn power_off(self) -> Modem<T, PoweredOff> {
        self.into_state()
    }
}

impl<T> Modem<T, GnssActive> {
    /// Stops the GNSS engine and frees the RF front end (M2: `AT+CGNSPWR=0`).
    #[must_use]
    pub fn stop_gnss(self) -> Modem<T, Idle> {
        self.into_state()
    }
}

impl<T> Modem<T, CellularActive> {
    /// Closes the data session and frees the RF front end (M2: `AT+CNACT=0,0`).
    #[must_use]
    pub fn detach_cellular(self) -> Modem<T, Idle> {
        self.into_state()
    }
}

#[cfg(test)]
mod tests {
    use core::mem::size_of;

    use super::*;

    #[test]
    fn starts_powered_off() {
        assert_eq!(Modem::new(()).state(), StateKind::PoweredOff);
    }

    #[test]
    fn full_duty_cycle_walks_every_state() {
        let off = Modem::new(7_u8);
        let idle = off.power_on();
        assert_eq!(idle.state(), StateKind::Idle);

        let gnss = idle.start_gnss();
        assert_eq!(gnss.state(), StateKind::GnssActive);

        let cellular = gnss.stop_gnss().attach_cellular();
        assert_eq!(cellular.state(), StateKind::CellularActive);

        let off = cellular.detach_cellular().power_off();
        assert_eq!(off.state(), StateKind::PoweredOff);
        assert_eq!(off.release(), 7, "transport survives every transition");
    }

    #[test]
    fn typestate_is_zero_cost() {
        assert_eq!(size_of::<Modem<u32, CellularActive>>(), size_of::<u32>());
        assert_eq!(size_of::<Modem<(), Idle>>(), 0);
    }
}
