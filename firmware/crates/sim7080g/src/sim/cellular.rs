//! Cellular RF, the SIM, registration, signal quality, the serving cell and
//! the PDP context.

use super::core::SimCore;

impl SimCore<'_> {
    /// The cellular commands. `false`: not one of them.
    pub(super) fn respond_cellular(&mut self, command: &str) -> bool {
        match command {
            "AT+CNMP=38" => self.ok(),
            "AT+CFUN=0" => self.cellular_rf_off(),
            "AT+CFUN=1" => self.cellular_rf_on(),
            "AT+CFUN?" => {
                let cfun = self.cfun;
                self.answer(format_args!("+CFUN: {cfun}"));
            }
            "AT+CPIN?" => self.cpin(),
            "AT+CEREG?" => self.cereg(),
            "AT+CSQ" => self.csq(),
            "AT+CENG=1,1" => {
                if !self.ceng_on {
                    self.ceng_since_ms = self.now_ms;
                }
                self.ceng_on = true;
                self.ok();
            }
            "AT+CENG=0" => {
                self.ceng_on = false;
                self.ok();
            }
            "AT+CENG?" => self.ceng(),
            "AT+CPSI?" => self.cpsi(),
            "AT+CNACT?" => {
                let (status, ip) = if self.pdp_active {
                    (1, "10.64.12.7")
                } else {
                    (0, "0.0.0.0")
                };
                self.info(format_args!("+CNACT: 0,{status},\"{ip}\""));
                self.answer(format_args!("+CNACT: 1,0,\"0.0.0.0\""));
            }
            "AT+CNACT=0,1" => self.pdp_on(),
            "AT+CNACT=0,0" => self.pdp_off(),
            _ if command.starts_with("AT+CMNB=") || command.starts_with("AT+CNCFG=") => self.ok(),
            _ => return false,
        }
        true
    }

    /// `AT+CFUN=1`: cellular RF on. From `+CFUN: 0` the SIM re-initialises.
    fn cellular_rf_on(&mut self) {
        if self.cfun == 0 {
            self.cfun = 1;
            self.sim_ready_at_ms = self
                .now_ms
                .saturating_add(u64::from(self.config.sim_reinit_ms));
            self.sim_busy_polls = 0;
        }
        self.ok();
    }

    /// `AT+CFUN=0`: cellular RF off. The SIM is powered down (a real
    /// SIM7080G prints `+CPIN: NOT READY` before `OK`), registration is
    /// lost and an active PDP context is dropped. Already off: `OK` alone.
    fn cellular_rf_off(&mut self) {
        if self.cfun == 0 {
            self.ok();
            return;
        }
        self.cfun = 0;
        self.cereg_polls = 0;
        self.csq_polls = 0;
        self.ceng_polls = 0;
        self.cpsi_polls = 0;
        self.http_connected = false;
        let pdp_was_active = core::mem::replace(&mut self.pdp_active, false);
        self.answer(format_args!("+CPIN: NOT READY"));
        if pdp_was_active {
            self.info(format_args!("+APP PDP: 0,DEACTIVE"));
        }
    }

    /// `AT+CPIN?`: `+CME ERROR: 10` without a SIM or with cellular RF off,
    /// a SIM still re-initialising after `AT+CFUN=1` (see
    /// [`super::SimConfig::sim_reinit_ms`]), otherwise `READY`.
    fn cpin(&mut self) {
        if !self.config.sim_ready || self.cfun == 0 {
            self.info(format_args!("+CME ERROR: 10"));
        } else if self.now_ms < self.sim_ready_at_ms {
            let poll = self.sim_busy_polls;
            self.sim_busy_polls = poll.saturating_add(1);
            match poll % 3 {
                0 => self.info(format_args!("+CME ERROR: 14")),
                1 => self.answer(format_args!("+CPIN: NOT READY")),
                _ => self.info(format_args!("+CME ERROR: 10")),
            }
        } else {
            self.answer(format_args!("+CPIN: READY"));
        }
    }

    fn cereg(&mut self) {
        if self.cfun == 0 {
            // No cellular RF: not registered, not searching.
            self.answer(format_args!("+CEREG: 0,0"));
            return;
        }
        let stat = if self.cereg_polls < self.config.registration_polls {
            2
        } else {
            self.config.registration_stat
        };
        self.cereg_polls = self.cereg_polls.saturating_add(1);
        self.answer(format_args!("+CEREG: 0,{stat}"));
    }

    fn csq(&mut self) {
        let csq = if self.csq_polls < self.config.csq_unknown_polls {
            99
        } else {
            self.config.csq
        };
        self.csq_polls = self.csq_polls.saturating_add(1);
        self.answer(format_args!("+CSQ: {csq},99"));
    }

    /// `AT+CENG?`: the configured lines for this moment, or no service.
    fn ceng(&mut self) {
        let known = self.ceng_polls >= self.config.cell_unknown_polls;
        self.ceng_polls = self.ceng_polls.saturating_add(1);
        let on_ms = self.now_ms.saturating_sub(self.ceng_since_ms);
        let later = self.config.cell_ceng_later.iter().rev();
        let lines = later
            .filter(|(from_ms, _)| on_ms >= u64::from(*from_ms))
            .map(|(_, lines)| *lines)
            .next()
            .or(self.config.cell_ceng);
        match lines {
            Some(lines) if known && self.ceng_on && self.cfun != 0 => {
                for line in lines {
                    self.info(format_args!("+CENG: {line}"));
                }
            }
            _ => {
                let mode = u8::from(self.ceng_on);
                self.info(format_args!("+CENG: {mode},1,0,NO SERVICE"));
            }
        }
        self.ok();
    }

    /// `AT+CPSI?`: the configured line, or no service.
    fn cpsi(&mut self) {
        let known = self.cpsi_polls >= self.config.cell_unknown_polls;
        self.cpsi_polls = self.cpsi_polls.saturating_add(1);
        let line = self
            .config
            .cell_cpsi
            .filter(|_| known && self.cfun != 0)
            .unwrap_or("NO SERVICE,Online");
        self.answer(format_args!("+CPSI: {line}"));
    }

    /// `AT+CNACT=0,1`: `ERROR` if already active or not registered.
    fn pdp_on(&mut self) {
        let registered = self.cfun != 0
            && self.cereg_polls > self.config.registration_polls
            && matches!(self.config.registration_stat, 1 | 5);
        if self.pdp_active || !registered {
            self.error();
        } else {
            self.pdp_active = true;
            self.ok();
            self.info(format_args!("+APP PDP: 0,ACTIVE"));
        }
    }

    /// `AT+CNACT=0,0`: `ERROR` if already inactive.
    fn pdp_off(&mut self) {
        if self.pdp_active {
            self.pdp_active = false;
            self.http_connected = false;
            self.ok();
            self.info(format_args!("+APP PDP: 0,DEACTIVE"));
        } else {
            self.error();
        }
    }
}
