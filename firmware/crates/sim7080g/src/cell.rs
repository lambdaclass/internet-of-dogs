//! The serving cell and its neighbors, as the modem reports them.
//!
//! [`Modem::read_cell_info`] asks an attached modem which cell it is on, for
//! the optional `"cell"` member of the telemetry requests
//! (`protocol/README.md`, section 3.3):
//!
//! 1. `AT+CENG=1,1` turns engineering mode on, `AT+CENG?` reads the serving
//!    cell and up to [`MAX_CELL_NEIGHBORS`] neighbors, `AT+CENG=0` turns it
//!    off again;
//! 2. if that names no cell, `AT+CPSI?` reads the serving cell alone.
//!
//! It is diagnostic: no failure here ever fails an attach or an upload.
//!
//! # Waiting for neighbors
//!
//! Neighbors show up one at a time. On an indoor bench, `AT+CENG?` every 2 s
//! had none for the first 10 s after `AT+CENG=1,1`, one from 12 s and two
//! from 28 s, so the single read above sees the serving cell alone.
//!
//! [`SessionSettings::ceng_neighbor_wait_ms`](crate::SessionSettings) (0, no
//! wait, by default) trades time for them. `AT+CENG=1,1` is then sent after
//! the attach and stays on while the HTTP session opens. With the session
//! open, `AT+CENG?` is asked at once and every [`NEIGHBOR_POLL_MS`], until it
//! has [`ENOUGH_NEIGHBORS`] or the wait is over, and `AT+CENG=0` follows. The
//! answer with the most neighbors counts, the latest of equals. There is one
//! wait per attach, whatever it found. A modem that stops answering or a
//! dropped PDP context ends it early, and a session that fails before it, or
//! a detach, still sends `AT+CENG=0`.
//!
//! # What firmware `1951B17SIM7080` answers
//!
//! Bench capture on LTE Cat-M1, identities replaced by synthetic ones:
//!
//! ```text
//! +CENG: 1,1,1,LTE CAT-M1
//! +CENG: 0,"9260,69,-103,-67,-20,-11,12345,1000001,722,07,255"
//! +CPSI: LTE CAT-M1,Online,722-07,0x3039,1000001,69,EUTRAN-BAND28,9260,3,3,-20,-103,-67,-11
//! ```
//!
//! - **Number base.** `+CENG` prints both `<tac>` and `<cellid>` in decimal
//!   (checked against `AT+CEREG?`; the manuals V1.02 and V1.05 disagree).
//!   `+CPSI` prints `<tac>` in hexadecimal with a `0x` prefix and `<cellid>`
//!   in decimal. A `0x` prefix is honoured in either.
//! - **Order.** `+CENG` reports RSRP, RSSI, RSRQ, SINR; `+CPSI` reports
//!   RSRQ, RSRP, RSSI, SINR.
//! - **Settling.** Right after the PDP context came up, `+CENG` was already
//!   right while `+CSQ` was still `99,99` and `+CPSI` still held
//!   placeholders (`PCI` 0, RSRQ 0, RSRP 0, RSSI 125, SINR 0). The identity
//!   in such a `+CPSI` was right, so only its measurements are dropped.
//!
//! # Bounds
//!
//! Every value here is within the [`bounds`] of the protocol: the
//! constructors refuse a cell whose identity is not, and drop an optional
//! measurement that is not (`255`, "unknown"). The backend answers a request
//! with an out-of-range cell with `400`, which would make the collar discard
//! good fixes.
//!
//! # Privacy
//!
//! A cell identity is a coarse location. [`CellInfo`]'s `Debug` leaves `tac`
//! and `cell_id` out, and logs use [`CellSummary`], which has neither.

use core::fmt;
use core::ops::RangeInclusive;

use crate::at::Info;
use crate::error::ModemError;
use crate::modem::Modem;
use crate::parse;
use crate::platform::{ModemControl, Transport};
use crate::state::{CellularActive, ModemState};

/// Most neighbor cells kept and sent (`+CENG` reports at most this many).
pub const MAX_CELL_NEIGHBORS: usize = 6;

/// Pause between two `AT+CENG?` while waiting for neighbors, milliseconds.
pub const NEIGHBOR_POLL_MS: u32 = 2_000;

/// Neighbors that end the wait for them.
pub const ENOUGH_NEIGHBORS: usize = 2;

/// The inclusive bounds of the protocol (`protocol/README.md`, section 3.3).
/// The backend rejects a request with a value outside them.
pub mod bounds {
    use core::ops::RangeInclusive;

    /// Mobile country code.
    pub const MCC: RangeInclusive<u16> = 0..=999;
    /// Mobile network code.
    pub const MNC: RangeInclusive<u16> = 0..=999;
    /// Tracking area code.
    pub const TAC: RangeInclusive<u16> = 0..=u16::MAX;
    /// 28-bit E-UTRAN cell identity.
    pub const CELL_ID: RangeInclusive<u32> = 0..=268_435_455;
    /// Physical cell id.
    pub const PCI: RangeInclusive<u16> = 0..=503;
    /// Downlink channel number.
    pub const EARFCN: RangeInclusive<u32> = 0..=262_143;
    /// Reference signal received power, dBm.
    pub const RSRP: RangeInclusive<i16> = -156..=-40;
    /// Reference signal received quality, dB.
    pub const RSRQ: RangeInclusive<i16> = -34..=3;
    /// Received signal strength, dBm.
    pub const RSSI: RangeInclusive<i16> = -120..=-20;
    /// Signal to interference and noise ratio, dB.
    pub const SINR: RangeInclusive<i16> = -30..=40;
}

/// Radio access technology of the serving cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CellRat {
    /// LTE Cat-M1.
    LteCatM,
    /// NB-IoT.
    NbIot,
    /// LTE (another category).
    Lte,
    /// GSM.
    Gsm,
}

impl CellRat {
    /// Every value, in the order of the protocol.
    pub const ALL: [Self; 4] = [Self::LteCatM, Self::NbIot, Self::Lte, Self::Gsm];

    /// The protocol's `rat`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::LteCatM => "lte_cat_m",
            Self::NbIot => "nb_iot",
            Self::Lte => "lte",
            Self::Gsm => "gsm",
        }
    }

    /// The modem's `<System Mode>`, such as `LTE CAT-M1`. `None` for
    /// `NO SERVICE` and anything unknown.
    fn from_system_mode(text: &str) -> Option<Self> {
        // `LTE CAT-M1` was seen on the bench; the others are from the manual.
        [
            ("LTE CAT-M", Self::LteCatM),
            ("LTE NB-IOT", Self::NbIot),
            ("LTE CAT-NB", Self::NbIot),
            ("LTE", Self::Lte),
            ("GSM", Self::Gsm),
        ]
        .into_iter()
        .find(|(prefix, _)| {
            text.get(..prefix.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
        })
        .map(|(_, rat)| rat)
    }
}

/// `value` if it is within `bounds`.
fn within<T: Copy + PartialOrd>(value: Option<T>, bounds: &RangeInclusive<T>) -> Option<T> {
    value.filter(|value| bounds.contains(value))
}

/// The radio measurements of one cell; `None` for an unknown one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CellSignal {
    rsrp: Option<i16>,
    rsrq: Option<i16>,
    rssi: Option<i16>,
    sinr: Option<i16>,
}

impl CellSignal {
    /// Nothing known.
    pub const UNKNOWN: Self = Self {
        rsrp: None,
        rsrq: None,
        rssi: None,
        sinr: None,
    };

    /// Measurements in dBm (`rsrp`, `rssi`) and dB (`rsrq`, `sinr`). One
    /// outside its [`bounds`] becomes `None`.
    #[must_use]
    pub fn new(rsrp: Option<i16>, rsrq: Option<i16>, rssi: Option<i16>, sinr: Option<i16>) -> Self {
        Self {
            rsrp: within(rsrp, &bounds::RSRP),
            rsrq: within(rsrq, &bounds::RSRQ),
            rssi: within(rssi, &bounds::RSSI),
            sinr: within(sinr, &bounds::SINR),
        }
    }

    /// Reference signal received power, dBm.
    #[must_use]
    pub const fn rsrp(&self) -> Option<i16> {
        self.rsrp
    }

    /// Reference signal received quality, dB.
    #[must_use]
    pub const fn rsrq(&self) -> Option<i16> {
        self.rsrq
    }

    /// Received signal strength, dBm.
    #[must_use]
    pub const fn rssi(&self) -> Option<i16> {
        self.rssi
    }

    /// Signal to interference and noise ratio, dB.
    #[must_use]
    pub const fn sinr(&self) -> Option<i16> {
        self.sinr
    }
}

/// A neighbor cell. The modem reports no global identity for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CellNeighbor {
    earfcn: u32,
    pci: u16,
    signal: CellSignal,
}

impl CellNeighbor {
    /// Fills the unused slots of [`CellInfo`]; never handed out.
    const UNUSED: Self = Self {
        earfcn: 0,
        pci: 0,
        signal: CellSignal::UNKNOWN,
    };

    /// `None` if `earfcn` or `pci` is outside its [`bounds`].
    #[must_use]
    pub fn new(earfcn: u32, pci: u16, signal: CellSignal) -> Option<Self> {
        (bounds::EARFCN.contains(&earfcn) && bounds::PCI.contains(&pci)).then_some(Self {
            earfcn,
            pci,
            signal,
        })
    }

    /// Downlink channel number.
    #[must_use]
    pub const fn earfcn(&self) -> u32 {
        self.earfcn
    }

    /// Physical cell id.
    #[must_use]
    pub const fn pci(&self) -> u16 {
        self.pci
    }

    /// Radio measurements.
    #[must_use]
    pub const fn signal(&self) -> &CellSignal {
        &self.signal
    }
}

/// The serving cell, its measurements and its neighbors. Always within the
/// protocol's [`bounds`].
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct CellInfo {
    rat: CellRat,
    mcc: u16,
    mnc: u16,
    tac: u16,
    cell_id: u32,
    pci: Option<u16>,
    earfcn: Option<u32>,
    signal: CellSignal,
    /// The first `neighbor_count` are in use, the rest [`CellNeighbor::UNUSED`].
    neighbors: [CellNeighbor; MAX_CELL_NEIGHBORS],
    neighbor_count: usize,
}

impl CellInfo {
    /// A cell of which only the identity is known. `None` if a part of it is
    /// outside its [`bounds`].
    #[must_use]
    pub fn new(rat: CellRat, mcc: u16, mnc: u16, tac: u16, cell_id: u32) -> Option<Self> {
        let valid = bounds::MCC.contains(&mcc)
            && bounds::MNC.contains(&mnc)
            && bounds::CELL_ID.contains(&cell_id);
        valid.then_some(Self {
            rat,
            mcc,
            mnc,
            tac,
            cell_id,
            pci: None,
            earfcn: None,
            signal: CellSignal::UNKNOWN,
            neighbors: [CellNeighbor::UNUSED; MAX_CELL_NEIGHBORS],
            neighbor_count: 0,
        })
    }

    /// Sets the physical cell id and channel; one outside its [`bounds`]
    /// becomes `None`.
    #[must_use]
    pub fn with_channel(mut self, pci: Option<u16>, earfcn: Option<u32>) -> Self {
        self.pci = within(pci, &bounds::PCI);
        self.earfcn = within(earfcn, &bounds::EARFCN);
        self
    }

    /// Sets the radio measurements.
    #[must_use]
    pub const fn with_signal(mut self, signal: CellSignal) -> Self {
        self.signal = signal;
        self
    }

    /// Adds a neighbor. One beyond [`MAX_CELL_NEIGHBORS`] is ignored.
    pub fn push_neighbor(&mut self, neighbor: CellNeighbor) {
        if let Some(slot) = self.neighbors.get_mut(self.neighbor_count) {
            *slot = neighbor;
            self.neighbor_count += 1;
        }
    }

    /// Radio access technology.
    #[must_use]
    pub const fn rat(&self) -> CellRat {
        self.rat
    }

    /// Mobile country code.
    #[must_use]
    pub const fn mcc(&self) -> u16 {
        self.mcc
    }

    /// Mobile network code. A leading zero is lost: `07` is `7`.
    #[must_use]
    pub const fn mnc(&self) -> u16 {
        self.mnc
    }

    /// Tracking area code. Never log it.
    #[must_use]
    pub const fn tac(&self) -> u16 {
        self.tac
    }

    /// E-UTRAN cell identity. Never log it.
    #[must_use]
    pub const fn cell_id(&self) -> u32 {
        self.cell_id
    }

    /// Physical cell id.
    #[must_use]
    pub const fn pci(&self) -> Option<u16> {
        self.pci
    }

    /// Downlink channel number.
    #[must_use]
    pub const fn earfcn(&self) -> Option<u32> {
        self.earfcn
    }

    /// Radio measurements.
    #[must_use]
    pub const fn signal(&self) -> &CellSignal {
        &self.signal
    }

    /// The neighbors, in the modem's order.
    #[must_use]
    pub fn neighbors(&self) -> &[CellNeighbor] {
        self.neighbors
            .get(..self.neighbor_count)
            .unwrap_or_default()
    }

    /// What may be logged about this cell.
    #[must_use]
    pub const fn summary(&self) -> CellSummary {
        CellSummary {
            rat: self.rat,
            rsrp: self.signal.rsrp,
            neighbors: self.neighbor_count,
        }
    }
}

impl fmt::Debug for CellInfo {
    /// Everything but `tac` and `cell_id`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CellInfo")
            .field("rat", &self.rat)
            .field("mcc", &self.mcc)
            .field("mnc", &self.mnc)
            .field("pci", &self.pci)
            .field("earfcn", &self.earfcn)
            .field("signal", &self.signal)
            .field("neighbors", &self.neighbors())
            .finish_non_exhaustive()
    }
}

/// The non-identifying part of a [`CellInfo`], for logs:
/// `lte_cat_m rsrp=-103 neighbors=0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CellSummary {
    /// Radio access technology.
    pub rat: CellRat,
    /// Reference signal received power, dBm.
    pub rsrp: Option<i16>,
    /// Neighbor cells reported.
    pub neighbors: usize,
}

impl fmt::Display for CellSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} rsrp=", self.rat.name())?;
        match self.rsrp {
            Some(rsrp) => write!(f, "{rsrp}")?,
            None => f.write_str("?")?,
        }
        write!(f, " neighbors={}", self.neighbors)
    }
}

/// A signed measurement; `None` if it is not a number.
fn metric(text: &str) -> Option<i16> {
    parse::fixed_point(text, 0).and_then(|value| i16::try_from(value).ok())
}

/// An unsigned decimal number, or a hexadecimal one with a `0x` prefix.
fn decimal_or_hex(text: &str) -> Option<u32> {
    match text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        Some(digits) => parse::u32_hex(digits),
        None => parse::u32_dec(text),
    }
}

fn tac_field(text: &str) -> Option<u16> {
    decimal_or_hex(text).and_then(|tac| u16::try_from(tac).ok())
}

/// Splits `<index>,"<field>,<field>,..."` into the index and the fields.
fn quoted_line(rest: &str) -> Option<(u8, impl Iterator<Item = &str>)> {
    let (index, quoted) = rest.split_once(',')?;
    let fields = quoted.trim().strip_prefix('"')?.strip_suffix('"')?;
    Some((
        parse::u8_dec(index.trim())?,
        fields.split(',').map(str::trim),
    ))
}

/// The six fields that start every `+CENG` cell:
/// `<earfcn>,<pci>,<rsrp>,<rssi>,<rsrq>,<sinr>`.
fn ceng_radio<'a>(
    fields: &mut impl Iterator<Item = &'a str>,
) -> Option<(Option<u32>, Option<u16>, CellSignal)> {
    let earfcn = parse::u32_dec(fields.next()?);
    let pci = parse::u16_dec(fields.next()?);
    let rsrp = metric(fields.next()?);
    let rssi = metric(fields.next()?);
    let rsrq = metric(fields.next()?);
    let sinr = metric(fields.next()?);
    Some((earfcn, pci, CellSignal::new(rsrp, rsrq, rssi, sinr)))
}

/// Parses `<mode>,<Ncell>,<cell num>,<System Mode>`, the first line of
/// `AT+CENG?` (after `+CENG: `): the number of cells that follow and their
/// technology. `None` without service or cells.
#[must_use]
pub fn parse_ceng_header(rest: &str) -> Option<(u8, CellRat)> {
    let mut fields = rest.splitn(4, ',').map(str::trim);
    parse::u8_dec(fields.next()?)?;
    parse::u8_dec(fields.next()?)?;
    let cells = parse::u8_dec(fields.next()?).filter(|cells| *cells > 0)?;
    Some((cells, CellRat::from_system_mode(fields.next()?)?))
}

/// Parses the serving cell of `AT+CENG?` (after `+CENG: `):
/// `0,"<earfcn>,<pci>,<rsrp>,<rssi>,<rsrq>,<sinr>,<tac>,<cellid>,<mcc>,<mnc>,<tx power>"`.
///
/// `None` without a valid identity. A channel or measurement that is
/// malformed or out of range is only left out. `<tx power>` is ignored.
#[must_use]
pub fn parse_ceng_serving(rest: &str, rat: CellRat) -> Option<CellInfo> {
    let (0, mut fields) = quoted_line(rest)? else {
        return None;
    };
    let (earfcn, pci, signal) = ceng_radio(&mut fields)?;
    let tac = tac_field(fields.next()?)?;
    let cell_id = decimal_or_hex(fields.next()?)?;
    let mcc = parse::u16_dec(fields.next()?)?;
    let mnc = parse::u16_dec(fields.next()?)?;
    let cell = CellInfo::new(rat, mcc, mnc, tac, cell_id)?;
    Some(cell.with_channel(pci, earfcn).with_signal(signal))
}

/// Parses a neighbor of `AT+CENG?` (after `+CENG: `):
/// `<1-6>,"<earfcn>,<pci>,<rsrp>,<rssi>,<rsrq>,<sinr>"`.
#[must_use]
pub fn parse_ceng_neighbor(rest: &str) -> Option<CellNeighbor> {
    let (index, mut fields) = quoted_line(rest)?;
    if !(1..=MAX_CELL_NEIGHBORS).contains(&usize::from(index)) {
        return None;
    }
    let (earfcn, pci, signal) = ceng_radio(&mut fields)?;
    CellNeighbor::new(earfcn?, pci?, signal)
}

/// Parses the LTE answer of `AT+CPSI?` (after `+CPSI: `):
/// `<System Mode>,<Operation Mode>,<MCC>-<MNC>,<TAC>,<SCellID>,<PCellID>,<Frequency Band>,<earfcn>,<dlbw>,<ulbw>,<RSRQ>,<RSRP>,<RSSI>,<RSSNR>`.
///
/// `None` for `NO SERVICE` or without a valid identity. The placeholders of
/// an answer that has not settled yet (see the [module docs](self)) are left
/// out, `<PCellID>` included.
#[must_use]
pub fn parse_cpsi(rest: &str) -> Option<CellInfo> {
    let mut fields = rest.split(',').map(str::trim);
    let rat = CellRat::from_system_mode(fields.next()?)?;
    let _operation_mode = fields.next()?;
    let (mcc, mnc) = fields.next()?.split_once('-')?;
    let tac = tac_field(fields.next()?)?;
    let cell_id = decimal_or_hex(fields.next()?)?;
    let cell = CellInfo::new(
        rat,
        parse::u16_dec(mcc)?,
        parse::u16_dec(mnc)?,
        tac,
        cell_id,
    )?;

    // The identity is enough: anything missing from here on is unknown.
    let pci = fields.next().and_then(parse::u16_dec);
    let _band = fields.next();
    let earfcn = fields.next().and_then(parse::u32_dec);
    let _downlink_bandwidth = fields.next();
    let _uplink_bandwidth = fields.next();
    let mut next_metric = || fields.next().and_then(metric);
    let (rsrq, rsrp, rssi, sinr) = (next_metric(), next_metric(), next_metric(), next_metric());
    if (pci, rsrq, rsrp, rssi) == (Some(0), Some(0), Some(0), Some(125)) {
        return Some(cell.with_channel(None, earfcn));
    }
    let signal = CellSignal::new(rsrp, rsrq, rssi, sinr);
    Some(cell.with_channel(pci, earfcn).with_signal(signal))
}

/// Collects the lines of one `AT+CENG?` answer.
#[derive(Default)]
struct CengReport {
    rat: Option<CellRat>,
    cell: Option<CellInfo>,
}

impl CengReport {
    /// Takes one line (after `+CENG: `). The header comes first, then the
    /// serving cell, then the neighbors; a line that is none of them, or out
    /// of turn, is skipped.
    fn take(&mut self, rest: &str) {
        match (self.rat, self.cell.as_mut()) {
            (None, _) => self.rat = parse_ceng_header(rest).map(|(_, rat)| rat),
            (Some(rat), None) => self.cell = parse_ceng_serving(rest, rat),
            (Some(_), Some(cell)) => {
                if let Some(neighbor) = parse_ceng_neighbor(rest) {
                    cell.push_neighbor(neighbor);
                }
            }
        }
    }
}

/// The report with more neighbors, the later one of equals.
fn richer(earlier: Option<CellInfo>, later: Option<CellInfo>) -> Option<CellInfo> {
    match (earlier, later) {
        (Some(earlier), Some(later)) if earlier.neighbor_count > later.neighbor_count => {
            Some(earlier)
        }
        (earlier, later) => later.or(earlier),
    }
}

impl<T: Transport, C: ModemControl, S: ModemState> Modem<T, C, S> {
    /// `AT+CENG=0`, best effort, if [`Modem::enter_engineering_mode`] left
    /// the mode on. A modem that switched itself off is not asked.
    pub(crate) async fn leave_engineering_mode(&mut self) {
        let on = core::mem::take(&mut self.neighbor_wait_ms) != 0;
        if on && !self.at.urcs().powered_down {
            let _ = self.exec_ok(b"AT+CENG=0").await;
        }
    }
}

impl<T: Transport, C: ModemControl> Modem<T, C, CellularActive> {
    /// `AT+CENG=1,1`, best effort, and leaves the mode on: the next
    /// [`Self::read_cell_info`] waits up to `neighbor_wait_ms` for neighbors
    /// (see the [module docs](self)).
    pub(crate) async fn enter_engineering_mode(&mut self, neighbor_wait_ms: u32) {
        if self.exec_ok(b"AT+CENG=1,1").await.is_ok() {
            self.neighbor_wait_ms = neighbor_wait_ms;
        }
    }

    /// The serving cell and its neighbors: `AT+CENG?`, or `AT+CPSI?` if that
    /// names no cell (see the [module docs](self)). `None` if neither does.
    ///
    /// Best effort: the session is as usable afterwards as before. Costs
    /// about 40 ms on hardware, plus the wait for neighbors if there is one.
    /// A modem that stopped answering is not asked further, so the worst
    /// case adds two command deadlines.
    pub async fn read_cell_info(&mut self) -> Option<CellInfo> {
        let report = match self.neighbor_wait_ms {
            0 => self.engineering_report().await,
            wait_ms => self.await_neighbors(wait_ms).await,
        };
        match report {
            Ok(Some(cell)) => return Some(cell),
            Err(ModemError::Timeout | ModemError::Transport | ModemError::PoweredDown) => {
                return None;
            }
            // No service in it, or no such command.
            Ok(None) | Err(_) => {}
        }
        self.query(b"AT+CPSI?", "+CPSI:", parse_cpsi).await.ok()
    }

    /// `AT+CENG?` between `AT+CENG=1,1` and `AT+CENG=0`, which is sent
    /// whatever the read answered.
    async fn engineering_report(&mut self) -> Result<Option<CellInfo>, ModemError> {
        self.exec_ok(b"AT+CENG=1,1").await?;
        let report = self.query_engineering_mode().await;
        let _ = self.exec_ok(b"AT+CENG=0").await;
        report
    }

    /// `AT+CENG?` every [`NEIGHBOR_POLL_MS`] for up to `wait_ms`, until it
    /// has [`ENOUGH_NEIGHBORS`], then `AT+CENG=0`. Returns the richest
    /// report; an error only if there is none and the modem stopped
    /// answering.
    async fn await_neighbors(&mut self, wait_ms: u32) -> Result<Option<CellInfo>, ModemError> {
        let mut best = None;
        let mut waited_ms = 0;
        let ended = loop {
            match self.query_engineering_mode().await {
                Ok(cell) => best = richer(best, cell),
                Err(error) if error == ModemError::Timeout || error.is_link_dead() => {
                    break Err(error);
                }
                // A refused or garbled read: the next one may do better.
                Err(_) => {}
            }
            let enough = best.is_some_and(|cell| cell.neighbor_count >= ENOUGH_NEIGHBORS);
            // Without a PDP context the request is lost: do not delay the
            // next attach.
            if enough || waited_ms >= wait_ms || self.pdp_dropped() {
                break Ok(None);
            }
            let pause_ms = NEIGHBOR_POLL_MS.min(wait_ms - waited_ms);
            self.control.delay_ms(pause_ms).await;
            waited_ms += pause_ms;
        };
        self.leave_engineering_mode().await;
        best.map_or(ended, |cell| Ok(Some(cell)))
    }

    /// One `AT+CENG?`, in engineering mode.
    async fn query_engineering_mode(&mut self) -> Result<Option<CellInfo>, ModemError> {
        let mut report = CengReport::default();
        self.exec(b"AT+CENG?", Info::Prefixed("+CENG:"), &mut |line| {
            if let Some(rest) = line.strip_prefix("+CENG:") {
                report.take(rest.trim());
            }
        })
        .await?;
        Ok(report.cell)
    }
}

#[cfg(test)]
mod tests;
