//! What the collar may keep, and log, of a passive Wi-Fi scan.
//!
//! The board's `bench-wifi-scan` feature owns the radio and the heap it
//! needs. Everything decided about a scan's result is here, without either:
//! the privacy filter of `research/hybrid-positioning.md` §3.4, one entry
//! per access point however many passes heard it, whether home was in range,
//! and the counters of a series of scans.
//!
//! # Privacy
//!
//! - [`ScanResult::add`] is the only way in and always applies
//!   [`passes_privacy_filter`]. [`ScanResult::reportable`] yields only what
//!   passed.
//! - An SSID is looked at and never stored.
//! - A [`Bssid`] has no `Display`, and its `Debug` is redacted: logging one
//!   takes a deliberate call to [`Bssid::octets`].
//! - [`ScanSummary`] and [`ScanTally`], the text of the publishable log,
//!   hold counts and signal strengths only.

use core::fmt;

/// Access points kept per scan. The rest are counted
/// ([`ScanSummary::overflow`]), not kept.
pub const MAX_ACCESS_POINTS: usize = 128;

/// Home access points a build can name.
pub const MAX_HOME_BSSIDS: usize = 8;

/// The owner's opt-out from Wi-Fi positioning databases, at the end of an
/// SSID.
const OPT_OUT_SUFFIX: &str = "_nomap";

/// Channels that ESP-IDF's world-safe default leaves out.
const UPPER_CHANNELS: core::ops::RangeInclusive<u8> = 12..=13;

/// The MAC address of an access point. It locates whoever owns it, so it
/// never prints itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Bssid([u8; 6]);

impl Bssid {
    /// From the six octets, in transmission order.
    pub const fn new(octets: [u8; 6]) -> Self {
        Self(octets)
    }

    /// The raw address, for the private log of `bench-wifi-raw-bssid` only.
    pub const fn octets(self) -> [u8; 6] {
        self.0
    }

    /// Whether the address was made up by its device instead of assigned to
    /// a manufacturer: mostly phone hotspots and randomised radios, which
    /// move.
    pub const fn is_locally_administered(self) -> bool {
        let [first, ..] = self.0;
        first & 0x02 != 0
    }
}

impl fmt::Debug for Bssid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Bssid(<redacted>)")
    }
}

/// Whether an access point may be logged or uploaded: its address is not
/// locally administered, and its owner did not opt out with an SSID ending
/// in `_nomap`.
///
/// `ssid` is the text the driver could decode and `ssid_len` the length of
/// the whole SSID in bytes. `esp-radio` cuts the text at the first byte that
/// is not UTF-8, which would hide the suffix, so an SSID it could not decode
/// to the end counts as an opt-out. So does an empty one: a hidden network
/// does not say whether it opted out.
pub fn passes_privacy_filter(bssid: Bssid, ssid: &str, ssid_len: usize) -> bool {
    let readable = !ssid.is_empty() && ssid.len() == ssid_len;
    !bssid.is_locally_administered() && readable && !ssid.ends_with(OPT_OUT_SUFFIX)
}

/// The home access points to look for (`BENCH_HOME_BSSIDS`).
#[derive(Clone, Copy, Debug)]
pub struct HomeBssids([Option<Bssid>; MAX_HOME_BSSIDS]);

impl HomeBssids {
    /// None configured: whether home was seen is unknown.
    pub const NONE: Self = Self([None; MAX_HOME_BSSIDS]);

    /// Parses `aa:bb:cc:dd:ee:ff[,aa:bb:cc:dd:ee:ff...]`, without spaces and
    /// in any case; an empty text is [`Self::NONE`]. `None` for anything
    /// else, more than [`MAX_HOME_BSSIDS`] included. `const`, so a typo can
    /// fail the build instead of making every scan miss home.
    pub const fn parse(text: &str) -> Option<Self> {
        let mut list = [None; MAX_HOME_BSSIDS];
        let mut slots: &mut [Option<Bssid>] = &mut list;
        let mut rest = text.as_bytes();
        if rest.is_empty() {
            return Some(Self::NONE);
        }
        loop {
            let Some((bssid, tail)) = split_bssid(rest) else {
                return None;
            };
            let [slot, free @ ..] = slots else {
                return None;
            };
            *slot = Some(bssid);
            slots = free;
            rest = match tail {
                [] => return Some(Self(list)),
                [b',', more @ ..] => more,
                _ => return None,
            };
        }
    }

    /// Whether no home access point is configured.
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(Option::is_none)
    }

    fn contains(&self, bssid: Bssid) -> bool {
        self.0.iter().flatten().any(|home| *home == bssid)
    }
}

/// One `aa:bb:cc:dd:ee:ff` and the text after it.
const fn split_bssid(text: &[u8]) -> Option<(Bssid, &[u8])> {
    let [
        a1,
        a0,
        b':',
        b1,
        b0,
        b':',
        c1,
        c0,
        b':',
        d1,
        d0,
        b':',
        e1,
        e0,
        b':',
        f1,
        f0,
        rest @ ..,
    ] = text
    else {
        return None;
    };
    match (
        octet(*a1, *a0),
        octet(*b1, *b0),
        octet(*c1, *c0),
        octet(*d1, *d0),
        octet(*e1, *e0),
        octet(*f1, *f0),
    ) {
        (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)) => {
            Some((Bssid([a, b, c, d, e, f]), rest))
        }
        _ => None,
    }
}

const fn octet(high: u8, low: u8) -> Option<u8> {
    match (hex_digit(high), hex_digit(low)) {
        (Some(high), Some(low)) => Some(high << 4 | low),
        _ => None,
    }
}

const fn hex_digit(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

/// One access point as a scan heard it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccessPoint {
    /// Its address.
    pub bssid: Bssid,
    /// The channel it announces, which may not be the one being scanned.
    pub channel: u8,
    /// Signal strength, dBm.
    pub rssi_dbm: i8,
}

#[derive(Clone, Copy, Debug)]
struct Sighting {
    ap: AccessPoint,
    reportable: bool,
}

/// The access points of one scan, each once.
#[derive(Debug)]
pub struct ScanResult {
    /// Filled from the front.
    sightings: [Option<Sighting>; MAX_ACCESS_POINTS],
    overflow: usize,
}

impl Default for ScanResult {
    fn default() -> Self {
        Self::new()
    }
}

impl ScanResult {
    /// Nothing heard yet.
    pub const fn new() -> Self {
        Self {
            sightings: [None; MAX_ACCESS_POINTS],
            overflow: 0,
        }
    }

    /// Adds what one pass heard; see [`passes_privacy_filter`] for `ssid`
    /// and `ssid_len`.
    ///
    /// A pass over one channel also hears its neighbours, so an access point
    /// already added keeps its strongest signal, and stays out of the report
    /// if any of its sightings failed the filter.
    pub fn add(&mut self, ap: AccessPoint, ssid: &str, ssid_len: usize) {
        let reportable = passes_privacy_filter(ap.bssid, ssid, ssid_len);
        for slot in &mut self.sightings {
            match slot {
                Some(known) if known.ap.bssid == ap.bssid => {
                    known.reportable &= reportable;
                    if ap.rssi_dbm > known.ap.rssi_dbm {
                        known.ap = ap;
                    }
                    return;
                }
                Some(_) => {}
                None => {
                    *slot = Some(Sighting { ap, reportable });
                    return;
                }
            }
        }
        self.overflow = self.overflow.saturating_add(1);
    }

    /// The access points that passed the privacy filter.
    pub fn reportable(&self) -> impl Iterator<Item = AccessPoint> {
        self.heard()
            .filter(|sighting| sighting.reportable)
            .map(|sighting| sighting.ap)
    }

    /// What the publishable log says about this scan.
    ///
    /// `home` is matched before the filter: the owner named those access
    /// points, the match never leaves the collar, and an owner's `_nomap`
    /// is not a reason to miss home.
    pub fn summary(&self, home: &HomeBssids) -> ScanSummary {
        ScanSummary {
            heard: self.heard().count(),
            kept: self.reportable().count(),
            rssi_dbm: self.reportable().fold(None, |range, ap| {
                let (min, max) = range.unwrap_or((ap.rssi_dbm, ap.rssi_dbm));
                Some((min.min(ap.rssi_dbm), max.max(ap.rssi_dbm)))
            }),
            upper_channels: self
                .heard()
                .filter(|sighting| UPPER_CHANNELS.contains(&sighting.ap.channel))
                .count(),
            home_seen: (!home.is_empty()).then(|| {
                self.heard()
                    .any(|sighting| home.contains(sighting.ap.bssid))
            }),
            overflow: self.overflow,
        }
    }

    fn heard(&self) -> impl Iterator<Item = &Sighting> {
        self.sightings.iter().flatten()
    }
}

/// One scan in numbers. Names no access point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanSummary {
    /// Access points before the privacy filter.
    pub heard: usize,
    /// Access points after it.
    pub kept: usize,
    /// Weakest and strongest signal after the filter, dBm.
    pub rssi_dbm: Option<(i8, i8)>,
    /// Access points on channels 12 and 13, before the filter.
    pub upper_channels: usize,
    /// Whether a home access point was heard; `None` if none is configured.
    pub home_seen: Option<bool>,
    /// Sightings that found [`MAX_ACCESS_POINTS`] others already kept: in
    /// none of the counts above.
    pub overflow: usize,
}

impl fmt::Display for ScanSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ap_before={} ap_after={} ", self.heard, self.kept)?;
        match self.rssi_dbm {
            Some((min, max)) => write!(f, "rssi_min={min} rssi_max={max} ")?,
            None => f.write_str("rssi_min=n/a rssi_max=n/a ")?,
        }
        let home = match self.home_seen {
            Some(true) => "yes",
            Some(false) => "no",
            None => "n/a",
        };
        write!(f, "ap_ch12_13={} home={home}", self.upper_channels)?;
        if self.overflow > 0 {
            write!(f, " overflow={}", self.overflow)?;
        }
        Ok(())
    }
}

/// The scans of one setting, counted for the decision rules of Experiment B:
/// how often home was seen, and how often two or more usable access points
/// were.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanTally {
    scans: u32,
    failed: u32,
    two_or_more: u32,
    upper_channels: u32,
    /// `None` until a scan could tell.
    home_seen: Option<u32>,
}

impl ScanTally {
    /// Counts a scan that gave a result.
    pub fn record(&mut self, scan: &ScanSummary) {
        self.scans += 1;
        self.two_or_more += u32::from(scan.kept >= 2);
        self.upper_channels += u32::from(scan.upper_channels > 0);
        if let Some(seen) = scan.home_seen {
            self.home_seen = Some(self.home_seen.unwrap_or(0) + u32::from(seen));
        }
    }

    /// Counts a scan that gave none. It is in no other counter.
    pub fn record_failure(&mut self) {
        self.failed += 1;
    }
}

impl fmt::Display for ScanTally {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "scans={} failed={} two_or_more_aps={} with_ch12_13={} home_seen=",
            self.scans, self.failed, self.two_or_more, self.upper_channels
        )?;
        match self.home_seen {
            Some(seen) => write!(f, "{seen}"),
            None => f.write_str("n/a"),
        }
    }
}
