//! The GNSS engine: `AT+CGNS*`.

use super::SIM_GNSS_REPORT_CAPACITY;
use super::core::SimCore;
use crate::gnss::cgnsmod_fields;

/// A `+CGNSINF` body (after `+CGNSINF: `) with a good 3D fix in Buenos
/// Aires on 2026-12-14T14:30:00Z: 4.5 km/h, HDOP 1.1, 12 satellites in view,
/// HPA 15.9 m. Like every body the simulator sends by itself, it has the 18
/// fields of a real SIM7080G (see [`crate::gnss`]).
pub const SAMPLE_CGNSINF: &str =
    "1,1,20261214143000.000,-34.603700,-58.381600,25.500,4.500,90.0,0,,1.1,1.6,1.2,,12,,15.9,19.3";

/// A `+CGNSINF` body of a running engine without a fix, as a real SIM7080G
/// sends it after a cold start: a coarse default position and an HPA of
/// about 1,004 km.
pub const NO_FIX_CGNSINF: &str =
    "1,,,-38.419999,-63.580000,-13.009,,,1,,0.1,0.1,0.1,,,,1004447.8,6000.0";

/// The `+CGNSINF` body of a switched-off engine.
pub(crate) const ENGINE_OFF_CGNSINF: &str = "0,,,,,,,,,,,,,,,,,";

/// An XTRA file in the simulated GNSS engine, as `AT+CGNSXTRA` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SimXtraFile {
    /// `<validDiffHours>`: hours since the download; `-1` when the time is
    /// unknown.
    pub age_hours: i32,
    /// `<validDurationHours>`.
    pub validity_hours: u32,
}

impl SimCore<'_> {
    /// The GNSS commands. `false`: not one of them.
    pub(super) fn respond_gnss(&mut self, command: &str) -> bool {
        match command {
            "AT+CGNSPWR=1" => {
                self.gnss_on = true;
                self.ok();
            }
            "AT+CGNSPWR=0" => {
                self.gnss_on = false;
                self.ok();
            }
            "AT+CGNSINF" => self.cgnsinf(),
            "AT+CGNSMOD?" => {
                let mode = self.gnss_mode;
                self.answer(format_args!("+CGNSMOD: {mode}"));
            }
            // As `1951B17SIM7080` answers.
            "AT+CGNSMOD=?" => self.answer(format_args!("+CGNSMOD: 1,(0-1),(0-1),(0-1),(0-1)")),
            "AT+CGNSXTRA" => self.cgnsxtra(),
            "AT+CGNSCOLD" => self.cgnscold(),
            _ => match command.strip_prefix("AT+CGNSMOD=") {
                Some(args) => self.cgnsmod(args),
                None => return false,
            },
        }
        true
    }

    /// `AT+CGNSXTRA`: the stalled answer, the file's validity, or `ERROR`
    /// without a file.
    fn cgnsxtra(&mut self) {
        if self.xtra_stalled {
            // As `1951B17SIM7080` answered after `AT+CGNSCPY`.
            self.answer(format_args!("+CGNSXTRA: -2"));
        } else if let Some(SimXtraFile {
            age_hours,
            validity_hours,
        }) = self.xtra_file
        {
            // The manual leaves the download time's format open; this one
            // has a comma inside on purpose.
            self.answer(format_args!(
                "+CGNSXTRA: {age_hours},{validity_hours},\"2026/12/18,12:00:00\""
            ));
        } else {
            self.error();
        }
    }

    /// `AT+CGNSCOLD`, accepted only with the engine on (a simulator choice
    /// that pins the order the bench used: right after `AT+CGNSPWR=1`). It
    /// purges the XTRA file in the engine, but not the stalled state:
    /// `1951B17SIM7080` still answers `-2` afterwards.
    fn cgnscold(&mut self) {
        if self.gnss_on {
            self.xtra_file = None;
            self.stats.gnss_cold_starts += 1;
            self.ok();
        } else {
            self.error();
        }
    }

    fn cgnsinf(&mut self) {
        let reports = self.config.gnss_reports;
        let mut report = [0_u8; SIM_GNSS_REPORT_CAPACITY];
        let starved = self.gnss_on && self.antenna && self.cfun != 0;
        if starved {
            self.stats.starved_gnss_polls += 1;
        }
        let body = if !self.gnss_on {
            ENGINE_OFF_CGNSINF
        } else if !self.antenna || starved {
            // No antenna, or cellular RF holding the shared RF front end:
            // the engine runs but never fixes.
            NO_FIX_CGNSINF
        } else if let Some(len) = self.gnss_report {
            let src = self.gnss_buf.get(..len).unwrap_or(&[]);
            let dst = report.get_mut(..src.len()).unwrap_or(&mut []);
            dst.copy_from_slice(src);
            core::str::from_utf8(dst).unwrap_or(NO_FIX_CGNSINF)
        } else {
            let index = self.gnss_index.min(reports.len().saturating_sub(1));
            self.gnss_index = self.gnss_index.saturating_add(1);
            reports.get(index).copied().unwrap_or(NO_FIX_CGNSINF)
        };
        self.answer(format_args!("+CGNSINF: {body}"));
    }

    /// `AT+CGNSMOD=1,<glonass>,<beidou>,<galileo>,<qzss>`: accepted (and
    /// kept) unless it enables more extra constellations than
    /// [`super::SimConfig::gnss_max_extra_constellations`].
    fn cgnsmod(&mut self, args: &str) {
        match cgnsmod_fields(args) {
            Some(mode)
                if mode.count().saturating_sub(1) <= self.config.gnss_max_extra_constellations =>
            {
                self.gnss_mode = mode;
                self.stats.gnss_mode_writes += 1;
                self.ok();
            }
            // What `1951B17SIM7080` answers to `1,1,1,1,1` and `1,1,1,1,0`.
            Some(_) => self.info(format_args!("+CME ERROR: 3")),
            None => self.error(),
        }
    }
}
