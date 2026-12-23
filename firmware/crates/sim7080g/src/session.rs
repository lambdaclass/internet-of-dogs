//! `tracker_core::ports` adapters over the [`Modem`] typestate, so
//! `tracker_core::run_wake_cycle` drives the SIM7080G directly.
//!
//! The wake cycle borrows its GNSS port and its uplink port mutably at the
//! same time, but both are the same modem. The modem therefore lives in a
//! [`ModemSlot`] inside a [`RefCell`], and a [`ModemSession`] hands out two
//! adapters that share it:
//!
//! - [`ModemPositionSource`] ([`PositionSource`]): brings the modem to
//!   [`Idle`] (powering it on if needed), starts GNSS, runs
//!   [`Modem::acquire_fix`], stops GNSS and parks the modem [`Idle`] again.
//! - [`ModemUplink`] ([`TelemetryUplink`]): brings the modem to
//!   [`CellularActive`] (through [`Idle`]: from GNSS it stops GNSS first),
//!   stamps the session's signal strength on every fix that has none
//!   ([`with_session_rssi`]), encodes the batch body
//!   (`{"device_id":...,"points":[...],"cell":{...}}`, as many fixes as fit
//!   in 960 B),
//!   POSTs it to `/api/v1/telemetry/batch`, streams the response through
//!   [`ConfigExtractor`] and reports the backend verdict, the number of
//!   fixes sent and the piggybacked `"config"`.
//!
//! # Signal strength on uploaded fixes
//!
//! A fix is taken while the GNSS engine owns the RF front end, so it never
//! has a cellular signal strength of its own. The uplink therefore attaches
//! first and stamps [`AttachInfo::rssi_dbm`] (read once the data session is
//! up, see [`crate::cellular`]) on the fixes without one; a fix that already
//! carries a value keeps it. A known reading costs the upload no extra
//! command. If the attach could not read it (or a session reused from an
//! earlier request has none), the uplink opens the HTTP session first and
//! asks one best-effort `AT+CSQ` between `AT+SHCONN` and `AT+SHBOD`: a fast
//! warm attach can still answer `+CSQ: 99,99`, and by then the handshake has
//! kept the radio busy for seconds. Until the first field walk (2026-12-21)
//! the body was encoded before the attach, and all 9 fixes were stored with
//! `signal_rssi = NULL`.
//!
//! # Serving cell
//!
//! Right after each attach the session asks which cell it is on
//! ([`Modem::read_cell_info`]) and sends it as the `"cell"` of every batch of
//! that attach, until the modem detaches. An attach that could not tell is
//! asked again between `AT+SHCONN` and `AT+SHBOD`, like the signal strength.
//! If `AT+CSQ` is still unknown by then, the fixes are stamped with the RSSI
//! of the cell instead: on the bench `AT+CENG?` knew it while `AT+CSQ` still
//! answered `99,99`. The cell never fails an upload, and
//! [`SessionStats`] only keeps its non-identifying [`CellSummary`].
//!
//! # Outside the wake cycle
//!
//! [`ModemSession::park_idle`] brings the modem back to [`Idle`] with its
//! supply on, between two wake cycles of one boot (Live mode, see
//! `tracker_core::policy::live_warm_decision`), so the GNSS engine keeps its
//! ephemeris and time for a hot start.
//!
//! [`ModemSession::provision_ca_cert`] uses the same slot to install the
//! backend's CA certificate in the modem before the wake cycle runs, and
//! [`ModemSession::http_get_stream`] downloads a file of any size (a
//! firmware image) from the backend into a [`DownloadSink`], leaving the
//! modem detached and [`Idle`] afterwards.
//!
//! Every transition goes through the typestate API, so the adapters can only
//! use the RF front end the way the type system allows: there is no path
//! from GNSS to cellular that skips `Idle`. Failed transitions hand the
//! modem back; the adapters fall back to [`Modem::recover_to_idle`] and, if
//! that fails too, park it powered off. The slot never panics: it is
//! accessed only with `try_borrow_mut`, and the borrow is never held across
//! an `.await` (each operation takes the modem out, leaving
//! [`ModemSlot::InUse`], and puts it back). An operation whose future is
//! dropped half-way leaves the slot `InUse` and later calls report
//! [`SessionError::Unavailable`] instead of touching a modem in an unknown
//! state.
//!
//! # Compile-time RF exclusivity
//!
//! Each [`ModemSlot`] variant holds the modem in exactly the state it
//! names, so a slot cannot claim a state the modem is not in:
//!
//! ```compile_fail,E0308
//! use sim7080g::state::GnssActive;
//! use sim7080g::{Modem, ModemSlot};
//!
//! fn mislabel<T, C>(gnss: Modem<T, C, GnssActive>) -> ModemSlot<T, C> {
//!     // A GNSS-active modem is not a cellular one.
//!     ModemSlot::Cellular(gnss)
//! }
//! ```
//!
//! and a modem taken out of the cellular variant still cannot start GNSS:
//!
//! ```compile_fail,E0599
//! use sim7080g::{ModemControl, ModemSlot, Transport};
//!
//! async fn gnss_during_upload<T: Transport, C: ModemControl>(slot: ModemSlot<T, C>) {
//!     if let ModemSlot::Cellular(modem) = slot {
//!         let _ = modem.start_gnss().await;
//!     }
//! }
//! ```
//!
//! # Wiring
//!
//! ```
//! use core::cell::RefCell;
//!
//! use sim7080g::sim::{SimConfig, SimModem};
//! use sim7080g::{CellularConfig, HttpEndpoint, Modem, ModemSession, ModemSlot, SessionSettings, TlsConfig};
//! use tracker_core::ports::{PositionSource, TelemetryUplink};
//!
//! let sim = SimModem::new(SimConfig::DEFAULT);
//! let slot = RefCell::new(ModemSlot::Off(Modem::new(sim.uart(), sim.control())));
//! let endpoint = HttpEndpoint {
//!     base_url: "https://api.internet-of-dogs.test",
//!     tls: TlsConfig::Tls12 { ca_cert_name: "ca.pem" },
//!     bearer_token: Some("ptk_example"),
//! };
//! let session = ModemSession::new(&slot, SessionSettings::new([7; 16], endpoint, CellularConfig::new("iot")));
//! let (mut gnss, mut uplink) = (session.position_source(), session.uplink());
//! embassy_futures::block_on(async {
//!     let fix = gnss.acquire_fix(30).await.unwrap();
//!     let response = uplink.upload(&[fix]).await.unwrap();
//!     assert!(response.outcome.is_ack());
//!     assert!(session.power_off().await.unwrap().rails_off);
//! });
//! ```

use core::cell::{Cell, RefCell};
use core::fmt;

use tracker_core::cycle::MAX_BATCH_FIXES as CYCLE_MAX_BATCH_FIXES;
use tracker_core::ports::{PositionSource, TelemetryUplink, UplinkResponse};
use tracker_core::{TelemetryFix, UploadOutcome};

use crate::cell::{CellInfo, CellSummary};
use crate::cellular::{AttachInfo, CellularConfig};
use crate::config_json::{ConfigExtractor, ConfigParseError};
use crate::error::ModemError;
use crate::gnss::GnssCriteria;
use crate::http::{
    DownloadSink, HttpEndpoint, HttpResponse, LateReads, MAX_CA_CERT_BYTES, SAFE_BATCH_BODY_BYTES,
    TELEMETRY_BATCH_PATH, check_file_name, check_path,
};
use crate::json::encode_telemetry_batch_json_with_cell;
use crate::modem::{Modem, ShutdownReport};
use crate::platform::{ModemControl, Transport};
use crate::state::{CellularActive, GnssActive, Idle, ModemState, PoweredOff, StateKind};

/// The modem in whichever state it is, or a marker that an operation has
/// taken it.
pub enum ModemSlot<T, C> {
    /// Not running.
    Off(Modem<T, C, PoweredOff>),
    /// Booted, RF idle.
    Idle(Modem<T, C, Idle>),
    /// The GNSS engine owns the RF front end.
    Gnss(Modem<T, C, GnssActive>),
    /// A cellular data session owns the RF front end.
    Cellular(Modem<T, C, CellularActive>),
    /// Taken by an operation in progress (or lost because that operation's
    /// future was dropped before it finished).
    InUse,
}

impl<T, C> ModemSlot<T, C> {
    /// The state of the modem in the slot; `None` while [`Self::InUse`].
    #[must_use]
    pub const fn state(&self) -> Option<StateKind> {
        match self {
            Self::Off(_) => Some(StateKind::PoweredOff),
            Self::Idle(_) => Some(StateKind::Idle),
            Self::Gnss(_) => Some(StateKind::GnssActive),
            Self::Cellular(_) => Some(StateKind::CellularActive),
            Self::InUse => None,
        }
    }
}

impl<T, C> fmt::Debug for ModemSlot<T, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ModemSlot").field(&self.state()).finish()
    }
}

/// Why an adapter call failed. The batch stays queued, the fix is simply
/// missing; the wake cycle records it and carries on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SessionError {
    /// The slot is borrowed, or holds [`ModemSlot::InUse`] (another
    /// operation is running, or one was cancelled half-way and the modem
    /// was lost).
    Unavailable,
    /// The batch could not be encoded (an empty batch, or a buffer bug).
    Encode(ModemError),
    /// The modem failed. It has been parked in a safe state.
    Modem(ModemError),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => f.write_str("modem slot unavailable"),
            Self::Encode(error) => write!(f, "batch encoding failed: {error}"),
            Self::Modem(error) => write!(f, "{error}"),
        }
    }
}

impl core::error::Error for SessionError {}

/// What a [`ModemSession`] needs besides the modem.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SessionSettings<'a> {
    /// The device UUID put in every batch envelope.
    pub device_id: [u8; 16],
    /// Backend base URL, TLS and bearer token (never printed by `Debug`).
    pub endpoint: HttpEndpoint<'a>,
    /// Upload path, normally [`TELEMETRY_BATCH_PATH`].
    pub batch_path: &'a str,
    /// LTE-M / NB-IoT attach parameters.
    pub cellular: CellularConfig<'a>,
    /// GNSS fix quality gates.
    pub gnss: GnssCriteria,
}

impl<'a> SessionSettings<'a> {
    /// Settings with the batch path and [`GnssCriteria::DEFAULT`].
    #[must_use]
    pub const fn new(
        device_id: [u8; 16],
        endpoint: HttpEndpoint<'a>,
        cellular: CellularConfig<'a>,
    ) -> Self {
        Self {
            device_id,
            endpoint,
            batch_path: TELEMETRY_BATCH_PATH,
            cellular,
            gnss: GnssCriteria::DEFAULT,
        }
    }
}

/// What the adapters did, for logs and the RTC diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionStats {
    /// Successful power-ons.
    pub power_ons: u16,
    /// GNSS sessions started.
    pub gnss_sessions: u16,
    /// Successful network attaches.
    pub attaches: u16,
    /// HTTP requests that obtained a status.
    pub requests: u16,
    /// Recoveries that had to power-cycle the modem (feed
    /// `RtcState::modem_hard_resets`).
    pub hard_resets: u16,
    /// Last network attach.
    pub last_attach: Option<AttachInfo>,
    /// The serving cell of the last network attach, without its identity
    /// (`None`: not known).
    pub last_cell: Option<CellSummary>,
    /// Last HTTP status.
    pub last_status: Option<u16>,
    /// Last `AT+SHREAD` commands issued for one response.
    pub last_reads: u16,
    /// Last `"config"` that could not be taken from a `2xx`/`409` body.
    pub last_config_error: Option<ConfigParseError>,
    /// Last modem error.
    pub last_error: Option<ModemError>,
}

/// The modem shared by the two port adapters of one wake.
pub struct ModemSession<'a, T, C> {
    slot: &'a RefCell<ModemSlot<T, C>>,
    settings: SessionSettings<'a>,
    stats: Cell<SessionStats>,
    /// The serving cell of the current attach. Private, and not part of
    /// `Debug`: it is a coarse position.
    cell: Cell<Option<CellInfo>>,
}

impl<T, C> fmt::Debug for ModemSession<'_, T, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModemSession")
            .field("settings", &self.settings)
            .field("stats", &self.stats.get())
            .finish_non_exhaustive()
    }
}

/// Modem state after an operation, and its result.
type Outcome<T, C, R> = (ModemSlot<T, C>, Result<R, ModemError>);

/// `fix` as the uplink sends it: with `session_rssi_dbm` (the signal
/// strength of the data session that carries it) if it has no signal
/// strength of its own; a fix that already has one keeps it.
#[must_use]
pub const fn with_session_rssi(fix: TelemetryFix, session_rssi_dbm: Option<i16>) -> TelemetryFix {
    match (fix.signal_rssi_dbm(), session_rssi_dbm) {
        (None, Some(rssi_dbm)) => fix.with_signal_rssi_dbm(rssi_dbm),
        _ => fix,
    }
}

impl<'a, T: Transport, C: ModemControl> ModemSession<'a, T, C> {
    /// A session over `slot`.
    #[must_use]
    pub const fn new(slot: &'a RefCell<ModemSlot<T, C>>, settings: SessionSettings<'a>) -> Self {
        Self {
            slot,
            settings,
            stats: Cell::new(SessionStats {
                power_ons: 0,
                gnss_sessions: 0,
                attaches: 0,
                requests: 0,
                hard_resets: 0,
                last_attach: None,
                last_cell: None,
                last_status: None,
                last_reads: 0,
                last_config_error: None,
                last_error: None,
            }),
            cell: Cell::new(None),
        }
    }

    /// The settings.
    #[must_use]
    pub const fn settings(&self) -> &SessionSettings<'a> {
        &self.settings
    }

    /// Counters and last results.
    #[must_use]
    pub fn stats(&self) -> SessionStats {
        self.stats.get()
    }

    /// The [`PositionSource`] port.
    #[must_use]
    pub const fn position_source(&self) -> ModemPositionSource<'_, 'a, T, C> {
        ModemPositionSource { session: self }
    }

    /// The [`TelemetryUplink`] port.
    #[must_use]
    pub const fn uplink(&self) -> ModemUplink<'_, 'a, T, C> {
        ModemUplink { session: self }
    }

    /// Powers the modem off from whatever state it is in: back to [`Idle`]
    /// first, then the graceful `AT+CPOWD=1` sequence; if `Idle` cannot be
    /// reached, the rails are cut.
    ///
    /// # Errors
    ///
    /// [`SessionError::Unavailable`] if the slot cannot be taken.
    pub async fn power_off(&self) -> Result<ShutdownReport, SessionError> {
        let slot = self.take()?;
        let report = match slot {
            ModemSlot::Off(modem) => {
                self.put(ModemSlot::Off(modem));
                return Ok(ShutdownReport {
                    graceful: true,
                    rails_off: true,
                });
            }
            ModemSlot::InUse => {
                self.put(ModemSlot::InUse);
                return Err(SessionError::Unavailable);
            }
            other => match self.to_idle(other).await {
                Ok(idle) => {
                    let (off, report) = idle.power_off().await;
                    self.put(ModemSlot::Off(off));
                    report
                }
                Err((slot, error)) => {
                    self.note_error(error);
                    let (off, report) = force_off(slot).await;
                    self.put(off);
                    report
                }
            },
        };
        Ok(report)
    }

    /// Parks the modem [`Idle`] with its supply (`DC3`) still on, between
    /// two wake cycles of one boot: the data session is closed and detached
    /// (`AT+SHDISC`, `AT+CNACT=0,0`), a running GNSS engine is stopped
    /// (antenna `BLDO2` off), and nothing is powered off, so the GNSS
    /// engine keeps its ephemeris and time for a hot start on the next
    /// cycle.
    ///
    /// A modem that is already [`Idle`] is left as it is, and a powered-off
    /// one stays off: it is not switched on just to be parked. A detach that
    /// fails is recovered with [`Modem::recover_to_idle`] (a power cycle
    /// counts in [`SessionStats::hard_resets`]); if that fails too, the
    /// modem is left powered off and the error returned.
    ///
    /// # Errors
    ///
    /// [`SessionError::Unavailable`] if the slot cannot be taken, or
    /// [`SessionError::Modem`] with the failed transition.
    pub async fn park_idle(&self) -> Result<(), SessionError> {
        self.with_modem(async |slot| match slot {
            ModemSlot::Off(off) => (ModemSlot::Off(off), Ok(())),
            other => match self.to_idle(other).await {
                Ok(idle) => (ModemSlot::Idle(idle), Ok(())),
                Err((slot, error)) => (slot, Err(error)),
            },
        })
        .await
    }

    /// Stores the PEM CA certificate `pem` in the modem file system as
    /// `name` and converts it for TLS (see [`Modem::provision_ca_cert`]),
    /// so HTTPS uploads with [`TlsConfig::Tls12`]`{ ca_cert_name: name }`
    /// can verify the backend.
    ///
    /// The modem is brought to [`Idle`] through the legal transitions
    /// (powered on from [`PoweredOff`], GNSS stopped, or the data session
    /// detached), the certificate is written, and the modem is left
    /// [`Idle`]. If the upload fails, [`Modem::recover_to_idle`] brings it
    /// back (a power cycle counts in [`SessionStats::hard_resets`]) or, as a
    /// last resort, parks it powered off. A bad `name` or `pem` is refused
    /// before any AT traffic, so a misconfigured collar never wakes the
    /// modem for nothing.
    ///
    /// Needs no network. The certificate is public; nothing secret is
    /// logged or sent.
    ///
    /// [`TlsConfig::Tls12`]: crate::http::TlsConfig::Tls12
    ///
    /// # Errors
    ///
    /// - [`SessionError::Unavailable`] if the slot cannot be taken;
    /// - [`SessionError::Modem`] with [`ModemError::InvalidArgument`]
    ///   (`"ca_cert_name"` or `"pem"`) or [`ModemError::BodyTooLarge`] for
    ///   input the modem would refuse, without touching the modem;
    /// - [`SessionError::Modem`] with the failing transition or AT command.
    pub async fn provision_ca_cert(&self, name: &str, pem: &[u8]) -> Result<(), SessionError> {
        if let Err(error) = check_ca_upload(name, pem) {
            self.note_error(error);
            return Err(SessionError::Modem(error));
        }
        self.with_modem(async |slot| self.upload_ca_cert(slot, name, pem).await)
            .await
    }

    /// Downloads `path` from the session's endpoint (`GET`, see
    /// [`Modem::http_get_with`]) into `sink`, refusing a body longer than
    /// `max_bytes` before reading any of it.
    ///
    /// The modem goes from whatever state it is in to [`Idle`] (powered on,
    /// GNSS stopped), attaches ([`CellularActive`]), downloads, and is
    /// detached back to [`Idle`] whether the download worked or not: a
    /// download is a one-off, the radio is not left attached. If the
    /// detach fails, [`Modem::recover_to_idle`] brings it back (a power
    /// cycle counts in [`SessionStats::hard_resets`]) or, as a last resort,
    /// parks it powered off. A PDP context the network dropped mid-download
    /// is reported as [`ModemError::PdpDeactivated`] and re-established by
    /// the next call. A bad endpoint or `path` is refused before any AT
    /// traffic.
    ///
    /// On success the response says how much of the body the sink took
    /// ([`HttpResponse::body_len`]); comparing it with
    /// [`HttpResponse::content_length`] tells a complete download from one
    /// the sink stopped.
    ///
    /// # Errors
    ///
    /// - [`SessionError::Unavailable`] if the slot cannot be taken;
    /// - [`SessionError::Modem`] with [`ModemError::InvalidArgument`]
    ///   without touching the modem, [`ModemError::BodyTooLarge`] for a
    ///   body above `max_bytes`, or the failing transition or AT command.
    pub async fn http_get_stream<D: DownloadSink + ?Sized>(
        &self,
        path: &str,
        max_bytes: usize,
        sink: &mut D,
    ) -> Result<HttpResponse, SessionError> {
        if let Err(error) = self
            .settings
            .endpoint
            .validate()
            .and_then(|()| check_path(path))
        {
            self.note_error(error);
            return Err(SessionError::Modem(error));
        }
        self.with_modem(async |slot| self.get(slot, path, max_bytes, sink).await)
            .await
    }

    fn update(&self, change: impl FnOnce(&mut SessionStats)) {
        let mut stats = self.stats.get();
        change(&mut stats);
        self.stats.set(stats);
    }

    fn note_error(&self, error: ModemError) {
        self.update(|stats| stats.last_error = Some(error));
    }

    /// Takes the modem out of the slot, leaving [`ModemSlot::InUse`].
    fn take(&self) -> Result<ModemSlot<T, C>, SessionError> {
        let mut slot = self
            .slot
            .try_borrow_mut()
            .map_err(|_| SessionError::Unavailable)?;
        match core::mem::replace(&mut *slot, ModemSlot::InUse) {
            ModemSlot::InUse => Err(SessionError::Unavailable),
            modem => Ok(modem),
        }
    }

    /// Puts the modem back. The slot was left `InUse` by [`Self::take`]
    /// and nothing else can borrow it meanwhile (single-threaded, and no
    /// borrow is held across an `.await`), so this cannot fail in practice;
    /// if it ever did, the modem would be dropped, i.e. "lost" exactly as if
    /// the operation had been cancelled.
    fn put(&self, modem: ModemSlot<T, C>) {
        if let Ok(mut slot) = self.slot.try_borrow_mut() {
            *slot = modem;
        }
    }

    /// Runs `operation` on the modem taken out of the slot and puts the
    /// resulting state back.
    async fn with_modem<R, F>(&self, operation: F) -> Result<R, SessionError>
    where
        F: AsyncFnOnce(ModemSlot<T, C>) -> Outcome<T, C, R>,
    {
        let modem = self.take()?;
        let (modem, result) = operation(modem).await;
        self.put(modem);
        result.map_err(|error| {
            self.note_error(error);
            SessionError::Modem(error)
        })
    }

    /// Recovers a modem stuck in state `S` back to [`Idle`]; parks it
    /// powered off if every recovery level fails.
    #[allow(
        clippy::result_large_err,
        reason = "the error hands the modem (and its fixed AT buffers) back by value; Ok is as large, and there is no heap to box it"
    )]
    async fn recover<S: ModemState>(
        &self,
        modem: Modem<T, C, S>,
    ) -> Result<Modem<T, C, Idle>, (ModemSlot<T, C>, ModemError)> {
        match modem.recover_to_idle().await {
            Ok((idle, report)) => {
                if report.is_hard_reset() {
                    self.update(|stats| stats.hard_resets = stats.hard_resets.saturating_add(1));
                }
                Ok(idle)
            }
            Err(failed) => Err((ModemSlot::Off(failed.modem), failed.error)),
        }
    }

    /// Brings the modem to [`Idle`] through the legal transitions.
    #[allow(
        clippy::result_large_err,
        reason = "the error hands the modem (and its fixed AT buffers) back by value; Ok is as large, and there is no heap to box it"
    )]
    async fn to_idle(
        &self,
        slot: ModemSlot<T, C>,
    ) -> Result<Modem<T, C, Idle>, (ModemSlot<T, C>, ModemError)> {
        // Whatever comes next, a data session does not survive it.
        self.cell.set(None);
        match slot {
            ModemSlot::Off(off) => match off.power_on().await {
                Ok(idle) => {
                    self.update(|stats| stats.power_ons = stats.power_ons.saturating_add(1));
                    Ok(idle)
                }
                Err(failed) => Err((ModemSlot::Off(failed.modem), failed.error)),
            },
            ModemSlot::Idle(idle) => Ok(idle),
            ModemSlot::Gnss(gnss) => match gnss.stop_gnss().await {
                Ok(idle) => Ok(idle),
                Err(failed) => self.recover(failed.modem).await,
            },
            ModemSlot::Cellular(cellular) => match cellular.detach_cellular().await {
                Ok(idle) => Ok(idle),
                Err(failed) => self.recover(failed.modem).await,
            },
            ModemSlot::InUse => Err((ModemSlot::InUse, ModemError::Unresponsive)),
        }
    }

    /// Brings the modem to [`CellularActive`] with a live PDP context.
    #[allow(
        clippy::result_large_err,
        reason = "the error hands the modem (and its fixed AT buffers) back by value; Ok is as large, and there is no heap to box it"
    )]
    async fn to_cellular(
        &self,
        slot: ModemSlot<T, C>,
    ) -> Result<Modem<T, C, CellularActive>, (ModemSlot<T, C>, ModemError)> {
        let slot = match slot {
            ModemSlot::Cellular(cellular) if !cellular.pdp_dropped() => return Ok(cellular),
            other => other,
        };
        let idle = self.to_idle(slot).await?;
        match idle.attach_cellular(&self.settings.cellular).await {
            Ok((mut cellular, info)) => {
                self.update(|stats| {
                    stats.attaches = stats.attaches.saturating_add(1);
                    stats.last_attach = Some(info);
                });
                self.note_cell(cellular.read_cell_info().await);
                Ok(cellular)
            }
            Err(failed) => Err((ModemSlot::Idle(failed.modem), failed.error)),
        }
    }

    async fn acquire(&self, slot: ModemSlot<T, C>, timeout_s: u32) -> Outcome<T, C, TelemetryFix> {
        let idle = match self.to_idle(slot).await {
            Ok(idle) => idle,
            Err((slot, error)) => return (slot, Err(error)),
        };
        let mut gnss = match idle.start_gnss().await {
            Ok(gnss) => gnss,
            Err(failed) => return (ModemSlot::Idle(failed.modem), Err(failed.error)),
        };
        self.update(|stats| stats.gnss_sessions = stats.gnss_sessions.saturating_add(1));
        let criteria = self.settings.gnss;
        let fix = gnss
            .acquire_fix(&criteria, timeout_s.saturating_mul(1_000))
            .await;
        // Free the RF front end at once: the upload follows.
        let slot = match gnss.stop_gnss().await {
            Ok(idle) => ModemSlot::Idle(idle),
            Err(failed) => match self.recover(failed.modem).await {
                Ok(idle) => ModemSlot::Idle(idle),
                Err((slot, _)) => slot,
            },
        };
        (slot, fix)
    }

    async fn upload_ca_cert(
        &self,
        slot: ModemSlot<T, C>,
        name: &str,
        pem: &[u8],
    ) -> Outcome<T, C, ()> {
        let mut idle = match self.to_idle(slot).await {
            Ok(idle) => idle,
            Err((slot, error)) => return (slot, Err(error)),
        };
        match idle.provision_ca_cert(name, pem).await {
            Ok(()) => (ModemSlot::Idle(idle), Ok(())),
            Err(error) => {
                // A failed or timed-out `AT+CFSWFILE` can leave the modem
                // waiting for file data: bring it back to a known `Idle`.
                let slot = match self.recover(idle).await {
                    Ok(idle) => ModemSlot::Idle(idle),
                    Err((slot, _)) => slot,
                };
                (slot, Err(error))
            }
        }
    }

    async fn get<D: DownloadSink + ?Sized>(
        &self,
        slot: ModemSlot<T, C>,
        path: &str,
        max_bytes: usize,
        sink: &mut D,
    ) -> Outcome<T, C, HttpResponse> {
        let mut cellular = match self.to_cellular(slot).await {
            Ok(cellular) => cellular,
            Err((slot, error)) => return (slot, Err(error)),
        };
        let result = cellular
            .http_get_with(&self.settings.endpoint, path, max_bytes, sink)
            .await;
        if let Ok(response) = &result {
            self.update(|stats| {
                stats.requests = stats.requests.saturating_add(1);
                stats.last_status = Some(response.status);
                stats.last_reads = response.reads;
            });
        }
        self.cell.set(None);
        // Detaching tolerates a context the network already dropped.
        let slot = match cellular.detach_cellular().await {
            Ok(idle) => ModemSlot::Idle(idle),
            Err(failed) => match self.recover(failed.modem).await {
                Ok(idle) => ModemSlot::Idle(idle),
                Err((slot, _)) => slot,
            },
        };
        (slot, result)
    }

    /// Attaches, stamps the session's signal strength on the fixes without
    /// one, encodes as many of the oldest as fit with the serving cell, and
    /// POSTs them. The signal strength and the cell are the last attach's.
    /// What that attach could not read is read once the HTTP session is open,
    /// and kept for the next request. Without any `AT+CSQ` reading, the RSSI
    /// of the cell stands in for it, on the fixes only:
    /// [`SessionStats::last_attach`] keeps saying that `AT+CSQ` is unknown,
    /// and the next request asks again.
    ///
    /// The outer result is the modem's; the inner one an encoding failure
    /// (the modem is fine and stays attached).
    async fn post_batch(
        &self,
        slot: ModemSlot<T, C>,
        batch: &[TelemetryFix],
    ) -> Outcome<T, C, Result<(Posted, usize), ModemError>> {
        let mut cellular = match self.to_cellular(slot).await {
            Ok(cellular) => cellular,
            Err((slot, error)) => return (slot, Err(error)),
        };
        let SessionSettings {
            endpoint,
            batch_path,
            ..
        } = &self.settings;
        let mut body = [0_u8; SAFE_BATCH_BODY_BYTES];
        let mut packed = 0;
        let mut extractor = ConfigExtractor::new();
        let attach_rssi_dbm = self.stats.get().last_attach.and_then(|info| info.rssi_dbm);
        let attach_cell = self.cell.get();
        let late = LateReads {
            rssi: attach_rssi_dbm.is_none(),
            cell: attach_cell.is_none(),
        };
        let result = if !late.rssi && !late.cell {
            match self.encode_batch(batch, attach_rssi_dbm, attach_cell.as_ref(), &mut body) {
                Ok((body, count)) => {
                    packed = count;
                    cellular
                        .http_post_json_with(endpoint, batch_path, body, &mut extractor)
                        .await
                        .map(Ok)
                }
                Err(error) => Ok(Err(error)),
            }
        } else {
            cellular
                .http_post_json_encoded_with(
                    endpoint,
                    batch_path,
                    late,
                    |answers| {
                        self.note_session_rssi(answers.rssi_dbm);
                        if late.cell {
                            self.note_cell(answers.cell);
                        }
                        let cell = attach_cell.or(answers.cell);
                        let rssi_dbm = attach_rssi_dbm
                            .or(answers.rssi_dbm)
                            .or_else(|| cell.and_then(|cell| cell.signal().rssi()));
                        let (body, count) =
                            self.encode_batch(batch, rssi_dbm, cell.as_ref(), &mut body)?;
                        packed = count;
                        Ok(body)
                    },
                    &mut extractor,
                )
                .await
        };
        let posted = result.map(|encoded| {
            encoded.map(|response| (self.record_response(&response, &extractor), packed))
        });
        // The modem stays attached for the next request; a dropped PDP
        // context is re-established by `to_cellular`.
        (ModemSlot::Cellular(cellular), posted)
    }

    /// Encodes as many of the oldest fixes of `batch` (at most
    /// [`CYCLE_MAX_BATCH_FIXES`]) as fit into `body`, with `session_rssi_dbm`
    /// on those without a signal strength, and with `cell` in the envelope.
    /// Returns the encoded bytes and how many fixes they carry.
    fn encode_batch<'b>(
        &self,
        batch: &[TelemetryFix],
        session_rssi_dbm: Option<i16>,
        cell: Option<&CellInfo>,
        body: &'b mut [u8; SAFE_BATCH_BODY_BYTES],
    ) -> Result<(&'b [u8], usize), ModemError> {
        let mut stamped = [TelemetryFix::PLACEHOLDER; CYCLE_MAX_BATCH_FIXES];
        let mut count = 0;
        for (out, fix) in stamped.iter_mut().zip(batch) {
            *out = with_session_rssi(*fix, session_rssi_dbm);
            count += 1;
        }
        let fixes = stamped.get(..count).unwrap_or_default();
        let (len, packed) =
            encode_telemetry_batch_json_with_cell(&self.settings.device_id, fixes, cell, body)?;
        let encoded = body.get(..len).ok_or(ModemError::BufferTooSmall)?;
        Ok((encoded, packed))
    }

    /// Keeps a signal strength read during a request, for the later requests
    /// of the same attach.
    fn note_session_rssi(&self, rssi_dbm: Option<i16>) {
        self.update(|stats| {
            if let (Some(info), Some(_)) = (stats.last_attach.as_mut(), rssi_dbm) {
                info.rssi_dbm = rssi_dbm;
            }
        });
    }

    /// Keeps the serving cell of the current attach.
    fn note_cell(&self, cell: Option<CellInfo>) {
        self.cell.set(cell);
        self.update(|stats| stats.last_cell = cell.map(|cell| cell.summary()));
    }

    /// Counts an answered batch and takes the piggybacked `"config"`.
    fn record_response(&self, response: &HttpResponse, extractor: &ConfigExtractor) -> Posted {
        let config = match response.status {
            200..=299 | 409 => extractor.finish(),
            _ => Err(ConfigParseError::NotFound),
        };
        self.update(|stats| {
            stats.requests = stats.requests.saturating_add(1);
            stats.last_status = Some(response.status);
            stats.last_reads = response.reads;
            if let (200..=299 | 409, Err(error)) = (response.status, config) {
                stats.last_config_error = Some(error);
            }
        });
        Posted {
            outcome: response.outcome,
            config: config.ok(),
        }
    }
}

/// What one POST produced.
struct Posted {
    outcome: UploadOutcome,
    config: Option<tracker_core::DeviceConfig>,
}

/// The checks [`Modem::provision_ca_cert`] makes before any AT traffic.
fn check_ca_upload(name: &str, pem: &[u8]) -> Result<(), ModemError> {
    check_file_name(name)?;
    if pem.is_empty() {
        return Err(ModemError::InvalidArgument("pem"));
    }
    if pem.len() > MAX_CA_CERT_BYTES {
        return Err(ModemError::BodyTooLarge {
            len: pem.len(),
            max: MAX_CA_CERT_BYTES,
        });
    }
    Ok(())
}

/// Cuts the rails of a modem in any state.
async fn force_off<T: Transport, C: ModemControl>(
    slot: ModemSlot<T, C>,
) -> (ModemSlot<T, C>, ShutdownReport) {
    let (off, report) = match slot {
        ModemSlot::Off(off) => off.force_power_off().await,
        ModemSlot::Idle(modem) => modem.force_power_off().await,
        ModemSlot::Gnss(modem) => modem.force_power_off().await,
        ModemSlot::Cellular(modem) => modem.force_power_off().await,
        ModemSlot::InUse => {
            return (
                ModemSlot::InUse,
                ShutdownReport {
                    graceful: false,
                    rails_off: false,
                },
            );
        }
    };
    (ModemSlot::Off(off), report)
}

/// [`PositionSource`] over a [`ModemSession`].
pub struct ModemPositionSource<'s, 'a, T, C> {
    session: &'s ModemSession<'a, T, C>,
}

impl<T, C> fmt::Debug for ModemPositionSource<'_, '_, T, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModemPositionSource")
            .finish_non_exhaustive()
    }
}

impl<T: Transport, C: ModemControl> PositionSource for ModemPositionSource<'_, '_, T, C> {
    type Error = SessionError;

    /// Powers the modem on if needed, runs GNSS for up to `timeout_s`
    /// seconds and leaves the modem [`Idle`] (GNSS stopped, antenna off).
    async fn acquire_fix(&mut self, timeout_s: u32) -> Result<TelemetryFix, SessionError> {
        let session = self.session;
        session
            .with_modem(async |slot| session.acquire(slot, timeout_s).await)
            .await
    }
}

/// [`TelemetryUplink`] over a [`ModemSession`].
pub struct ModemUplink<'s, 'a, T, C> {
    session: &'s ModemSession<'a, T, C>,
}

impl<T, C> fmt::Debug for ModemUplink<'_, '_, T, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModemUplink").finish_non_exhaustive()
    }
}

impl<T: Transport, C: ModemControl> TelemetryUplink for ModemUplink<'_, '_, T, C> {
    type Error = SessionError;

    /// The wake cycle's own cap: the encoder packs as many of them as fit
    /// in the 960-byte body (at least
    /// [`crate::json::GUARANTEED_BATCH_FIXES`]) and the response says how
    /// many were sent.
    const MAX_BATCH_FIXES: usize = CYCLE_MAX_BATCH_FIXES;

    /// Attaches if needed, stamps the session's signal strength on the
    /// fixes without one ([`with_session_rssi`]), encodes the oldest fixes
    /// of `batch` that fit and POSTs them. The modem stays attached for the
    /// next request.
    ///
    /// An empty batch is refused with [`SessionError::Encode`] before the
    /// modem is touched (it is never powered on for nothing); a batch the
    /// encoder refuses after the attach is [`SessionError::Encode`] too.
    async fn upload(&mut self, batch: &[TelemetryFix]) -> Result<UplinkResponse, SessionError> {
        let session = self.session;
        if batch.is_empty() {
            return Err(SessionError::Encode(ModemError::InvalidArgument("fixes")));
        }
        let (posted, packed) = session
            .with_modem(async |slot| session.post_batch(slot, batch).await)
            .await?
            .map_err(SessionError::Encode)?;
        let response = UplinkResponse::new(posted.outcome).with_fixes_sent(packed);
        Ok(match posted.config {
            Some(config) => response.with_config_update(config),
            None => response,
        })
    }
}

#[cfg(test)]
mod tests;
