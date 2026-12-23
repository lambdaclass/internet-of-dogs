//! The real SIM7080G wiring of the T-SIM7080G-S3.
//!
//! [`ModemPins`] owns the ESP32-S3 side of the modem for the whole boot and
//! lends it to the drivers for one wake ([`ModemPins::attach`]):
//!
//! - the AT-command UART: `UART1`, RX = GPIO4 (modem TXD), TX = GPIO5 (modem
//!   RXD), 115200 baud 8N1, async. esp-hal's async UART implements
//!   `embedded-io-async` 0.7, i.e. `sim7080g::Transport`;
//! - [`BoardModemControl`]: `sim7080g::ModemControl` over
//!   - PWRKEY on GPIO41, through an inverting transistor: *asserting*
//!     PWRKEY drives the GPIO **high**; released (low) at rest;
//!   - DTR on GPIO42, held low so the modem's UART never sleeps between
//!     commands (the driver does not use `AT+CSCLK`);
//!   - the AXP2101 rails: `DC3` (modem supply) and `BLDO2` (active GNSS
//!     antenna), through the shared PMU ([`pmu::set_rail`]);
//!   - `embassy_time` for delays and deadlines, feeding the phase watchdog
//!     ([`crate::watchdog`]) in every delay and every
//!     [`crate::watchdog::FEED_PERIOD`] while a command waits on its
//!     deadline (an HTTP request may legitimately wait 60 s, longer than
//!     the 45 s phase timeout, as long as the executor keeps running).
//!
//! Once the drivers are dropped (the modem powered off),
//! [`ModemPins::isolate`] takes the four pins back and leaves them
//! high-impedance for deep sleep: output driver off, input buffer off, no
//! pull resistor. esp-hal isolates GPIO41/42 (digital pads) at sleep entry by
//! itself, but GPIO4/5 are RTC-capable pads that it leaves alone, and a UART
//! TX left driving high into an unpowered modem's level shifter can leak.
//!
//! Attaching touches only the GPIOs and the UART. Power reaches the modem
//! only when the driver's `Modem::power_on` switches `DC3` on.
//!
//! Feature `bench-at-trace` wraps the UART in `TracedUart`, which logs the
//! AT traffic of whatever drives the modem.

use core::future::poll_fn;
use core::pin::{Pin as FuturePin, pin};
use core::task::Poll;

use embassy_time::{Duration, Timer, with_timeout};
use esp_hal::gpio::{Flex, InputConfig, Level, Output, OutputConfig, Pin, Pull};
use esp_hal::peripherals::{GPIO4, GPIO5, GPIO41, GPIO42, UART1};
use esp_hal::uart::{Config as UartConfig, ConfigError, Uart};
use sim7080g::{AsyncTimeout, ModemControl, TimedOut};

use crate::board;
use crate::pmu::{self, PmuError, SharedPmu};
use crate::watchdog::{FEED_PERIOD, Watchdogs};

/// The modem's AT-command UART, borrowed from [`ModemPins`] for `'d`.
#[cfg(not(feature = "bench-at-trace"))]
pub type ModemUart<'d> = Uart<'d, esp_hal::Async>;

/// The modem's AT-command UART, borrowed from [`ModemPins`] for `'d`, with
/// its traffic logged.
#[cfg(feature = "bench-at-trace")]
pub type ModemUart<'d> = traced_uart::TracedUart<'d>;

/// The ESP32-S3 side of the SIM7080G: `UART1` and the four signal pins.
pub struct ModemPins {
    uart: UART1<'static>,
    rx: GPIO4<'static>,
    tx: GPIO5<'static>,
    pwrkey: GPIO41<'static>,
    dtr: GPIO42<'static>,
}

impl ModemPins {
    /// Takes the peripherals. Configures nothing.
    pub fn new(
        uart: UART1<'static>,
        rx: GPIO4<'static>,
        tx: GPIO5<'static>,
        pwrkey: GPIO41<'static>,
        dtr: GPIO42<'static>,
    ) -> Self {
        crate::check_pin_map(&rx, board::modem::UART_RX, "modem UART RX");
        crate::check_pin_map(&tx, board::modem::UART_TX, "modem UART TX");
        crate::check_pin_map(&pwrkey, board::modem::PWRKEY, "modem PWRKEY");
        crate::check_pin_map(&dtr, board::modem::DTR, "modem DTR");
        Self {
            uart,
            rx,
            tx,
            pwrkey,
            dtr,
        }
    }

    /// Lends the pins to the drivers: configures `UART1` on GPIO4/5 and
    /// drives PWRKEY released (low) and DTR low (UART awake). The pins come
    /// back when both values are dropped. The control end feeds
    /// `watchdogs`' phase watchdog.
    ///
    /// # Errors
    ///
    /// The UART rejected the configuration.
    pub fn attach<'a>(
        &'a mut self,
        pmu: &'a SharedPmu,
        watchdogs: &'a Watchdogs,
    ) -> Result<(ModemUart<'a>, BoardModemControl<'a>), ConfigError> {
        let config = UartConfig::default().with_baudrate(board::modem::UART_BAUD);
        let uart = Uart::new(self.uart.reborrow(), config)?
            .with_rx(self.rx.reborrow())
            .with_tx(self.tx.reborrow())
            .into_async();
        #[cfg(feature = "bench-at-trace")]
        let uart = ModemUart::new(uart);
        let control = BoardModemControl {
            pwrkey: Output::new(self.pwrkey.reborrow(), Level::Low, OutputConfig::default()),
            _dtr: Output::new(self.dtr.reborrow(), Level::Low, OutputConfig::default()),
            pmu,
            watchdogs,
        };
        Ok((uart, control))
    }

    /// Leaves the four pins high-impedance (see the module docs) and
    /// releases `UART1`.
    pub fn isolate(self) -> IsolatedModemPins {
        IsolatedModemPins {
            _pins: [
                high_impedance(self.rx),
                high_impedance(self.tx),
                high_impedance(self.pwrkey),
                high_impedance(self.dtr),
            ],
        }
    }
}

/// The modem pins after [`ModemPins::isolate`]. The configuration is in the
/// GPIO registers; keeping the drivers only documents that the pins are
/// spoken for.
pub struct IsolatedModemPins {
    _pins: [Flex<'static>; 4],
}

/// Output driver off, input buffer off, no pull: the pad neither drives nor
/// loads the line.
fn high_impedance<'d>(pin: impl Pin + 'd) -> Flex<'d> {
    // `Flex::new` resets the pad to plain GPIO with the output driver and
    // the input buffer off; the rest makes that explicit and drops the pull.
    let mut flex = Flex::new(pin);
    flex.apply_input_config(&InputConfig::default().with_pull(Pull::None));
    flex.set_output_enable(false);
    flex.set_input_enable(false);
    flex
}

/// PWRKEY, DTR and the PMU rails of the SIM7080G, from
/// [`ModemPins::attach`].
pub struct BoardModemControl<'a> {
    pwrkey: Output<'a>,
    /// Held low for the whole session; kept so the pin stays driven.
    _dtr: Output<'a>,
    pmu: &'a SharedPmu,
    watchdogs: &'a Watchdogs,
}

impl AsyncTimeout for BoardModemControl<'_> {
    /// `future` with a deadline, feeding the phase watchdog every
    /// [`FEED_PERIOD`] while it is pending.
    async fn with_timeout<F: Future>(
        &mut self,
        timeout_ms: u32,
        future: F,
    ) -> Result<F::Output, TimedOut> {
        let watchdogs = self.watchdogs;
        watchdogs.feed();
        let mut future = pin!(future);
        let mut tick = Timer::after(FEED_PERIOD);
        let fed = poll_fn(move |cx| {
            if let Poll::Ready(output) = future.as_mut().poll(cx) {
                return Poll::Ready(output);
            }
            // Re-armed until pending, so the waker stays registered.
            while FuturePin::new(&mut tick).poll(cx).is_ready() {
                watchdogs.feed();
                tick = Timer::after(FEED_PERIOD);
            }
            Poll::Pending
        });
        let result = with_timeout(Duration::from_millis(u64::from(timeout_ms)), fed)
            .await
            .map_err(|_| TimedOut);
        watchdogs.feed();
        result
    }
}

impl ModemControl for BoardModemControl<'_> {
    type Error = PmuError;

    async fn set_pwrkey(&mut self, asserted: bool) -> Result<(), PmuError> {
        self.pwrkey
            .set_level(if asserted { Level::High } else { Level::Low });
        Ok(())
    }

    async fn set_modem_power(&mut self, enabled: bool) -> Result<(), PmuError> {
        pmu::set_rail(self.pmu, board::power::MODEM_RAIL, enabled).await
    }

    async fn set_gnss_antenna_power(&mut self, enabled: bool) -> Result<(), PmuError> {
        pmu::set_rail(self.pmu, board::power::GNSS_ANTENNA_RAIL, enabled).await
    }

    async fn delay_ms(&mut self, ms: u32) {
        self.watchdogs.feed();
        Timer::after(Duration::from_millis(u64::from(ms))).await;
        self.watchdogs.feed();
    }
}

/// `bench-at-trace`: the modem UART with its traffic logged.
#[cfg(feature = "bench-at-trace")]
mod traced_uart {
    use embassy_time::Instant;
    use esp_hal::Async;
    use esp_hal::uart::{IoError, RxError, TxError, Uart};
    use sim7080g::embedded_io_async::{ErrorType, Read, Write};
    use sim7080g::trace::{Direction, LineTracer};

    /// Forwards to the UART and logs every line that crosses it, stamped
    /// with the time since boot. The tracer redacts the bearer token.
    ///
    /// Logging blocks, and the UART receives into a 128-byte FIFO meanwhile
    /// (11 ms at 115200 baud). A USB host that reads the log keeps up; an
    /// overflow is logged as a receive error.
    pub struct TracedUart<'d> {
        uart: Uart<'d, Async>,
        tracer: LineTracer,
    }

    impl<'d> TracedUart<'d> {
        pub const fn new(uart: Uart<'d, Async>) -> Self {
            Self {
                uart,
                tracer: LineTracer::new(),
            }
        }

        /// As [`Uart::read_async`]. The driver reports any receive error as
        /// `ModemError::Transport`, so its cause is logged here.
        pub async fn read_async(&mut self, buf: &mut [u8]) -> Result<usize, RxError> {
            let result = self.uart.read_async(buf).await;
            match &result {
                Ok(len) => {
                    let received = buf.get(..*len).unwrap_or(&[]);
                    self.tracer.feed(Direction::Rx, received, log_line);
                }
                Err(error) => log::warn!("AT< [{} ms] UART receive error: {error}", now_ms()),
            }
            result
        }

        /// As [`Uart::write_async`].
        pub async fn write_async(&mut self, bytes: &[u8]) -> Result<usize, TxError> {
            let len = self.uart.write_async(bytes).await?;
            let sent = bytes.get(..len).unwrap_or(&[]);
            self.tracer.feed(Direction::Tx, sent, log_line);
            Ok(len)
        }
    }

    impl ErrorType for TracedUart<'_> {
        type Error = IoError;
    }

    impl Read for TracedUart<'_> {
        async fn read(&mut self, buf: &mut [u8]) -> Result<usize, IoError> {
            self.read_async(buf).await.map_err(IoError::Rx)
        }
    }

    impl Write for TracedUart<'_> {
        async fn write(&mut self, buf: &[u8]) -> Result<usize, IoError> {
            self.write_async(buf).await.map_err(IoError::Tx)
        }

        async fn flush(&mut self) -> Result<(), IoError> {
            self.uart.flush_async().await.map_err(IoError::Tx)
        }
    }

    fn log_line(direction: Direction, line: &str) {
        let ms = now_ms();
        match direction {
            Direction::Tx => log::info!("AT> [{ms} ms] {line}"),
            Direction::Rx => log::info!("AT< [{ms} ms] {line}"),
        }
    }

    fn now_ms() -> u64 {
        Instant::now().as_millis()
    }
}
