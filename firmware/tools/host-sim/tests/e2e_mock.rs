//! The milestone 3 end-to-end flow against the in-process mock backend
//! (`127.0.0.1:0`): exercises the std HTTP client, the batch codec, the
//! chunked `AT+SHREAD` config downlink and the whole collar stack without
//! Docker. The same flow runs against `backend/docker-compose.yml` with
//! `cargo run -p host-sim -- e2e --backend-url http://localhost:8080`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test helpers outside #[test] functions may assert freely"
)]

use host_sim::e2e::{self, Network};
use host_sim::mock_backend::MockBackend;
use tracker_core::TrackingMode;

/// `log` mentions `prefix` tokens, and every mention is redacted.
fn tokens_redacted(log: &str, prefix: &str) -> bool {
    let mut mentions = log.match_indices(prefix).peekable();
    mentions.peek().is_some()
        && mentions.all(|(at, _)| log[at + prefix.len()..].starts_with("<redacted"))
}

#[test]
fn e2e_flow_passes_against_the_mock_backend() {
    let mock = MockBackend::start().unwrap();
    let mut log = Vec::new();
    let report = match e2e::run(&mock.base_url(), &mut log) {
        Ok(report) => report,
        Err(error) => panic!("{error}\n{}", String::from_utf8_lossy(&log)),
    };
    let log = String::from_utf8(log).unwrap();

    assert_eq!(report.history_points, report.expected_points);
    assert_eq!(report.alerts.len(), 3, "{:?}", report.alerts);
    assert!(
        ["exited_safe_zone", "low_battery", "critical_battery"]
            .iter()
            .all(|kind| report.alerts.get(*kind) == Some(&1))
    );
    assert_eq!(
        report.status_count(409),
        1,
        "the retry after the lost answer"
    );
    assert_eq!(report.status_count(403), 1, "the old token after rotation");
    assert!(report.status_count(201) >= 10);

    // The outage wakes never touched the backend; the power-cut wake was
    // rolled back.
    let outage: Vec<_> = report
        .wakes
        .iter()
        .filter(|w| w.step.network == Network::NoCoverage)
        .collect();
    assert_eq!(outage.len(), 2);
    assert!(
        outage
            .iter()
            .all(|w| w.exchanges.iter().all(|e| e.backend_status.is_none()))
    );
    assert_eq!(report.wakes.iter().filter(|w| !w.committed).count(), 1);
    // Live mode ran from the persisted v2 configuration.
    assert!(
        report
            .wakes
            .iter()
            .any(|w| w.summary.mode == TrackingMode::Live && w.summary.next_sleep_s == 30)
    );
    // The final configuration is v3 (Normal) and the queue is empty.
    let last = report.wakes.last().unwrap();
    assert_eq!(last.stored_config.config_version, 3);
    assert_eq!(last.queued_after, 0);

    // Tokens never appear in the output: neither the collar's nor the
    // owner session's.
    assert!(
        !log.contains("ptk_0") && log.contains("ptk_<redacted"),
        "{log}"
    );
    assert!(tokens_redacted(&log, "ptk_"), "{log}");
    assert!(tokens_redacted(&log, "pts_"), "{log}");
    // Every request reached the mock over TCP, as one owner signed in once.
    let requests = mock.requests();
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.path == "/api/v1/auth/dev-session")
            .map(|r| r.status)
            .collect::<Vec<_>>(),
        [200]
    );
    assert!(
        requests.iter().all(|r| r.status != 401),
        "every owner call carried the session"
    );
    assert!(
        requests
            .iter()
            .any(|r| r.path == "/api/v1/telemetry/batch" && r.status == 409)
    );
    assert!(requests.iter().any(|r| r.path.ends_with("/rotate-token")));
}

#[test]
fn e2e_reports_an_unreachable_backend() {
    // Bind and drop a listener to get a port nobody listens on.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let error = e2e::run(&format!("http://127.0.0.1:{port}"), &mut std::io::sink()).unwrap_err();
    assert!(error.to_string().contains("I/O"), "{error}");
}
