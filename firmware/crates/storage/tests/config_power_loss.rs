//! Power-loss fault injection against the multi-record `ConfigStore`.
//!
//! The `config` partition holds four kinds of records side by side: the
//! `DeviceConfig`, the runtime `ProvisioningData`, the CA certificate (up to
//! eight chunk records committed by a metadata record) and the modem sync
//! record. A deterministic sequence of saves, certificate rotations,
//! identical re-saves and removals runs on simulated ESP32-S3 NOR flash
//! (four 4 KiB pages, so garbage collection runs constantly). For every
//! operation, and every single write or erase it performs, the operation is
//! replayed from a snapshot with the power cut at exactly that step, under
//! each [`Tear`] mode. After the "reboot" the test checks that:
//!
//! - reopening and reading every record never fails, and nothing needs a
//!   data-losing format;
//! - every record is either its pre-operation or its post-operation value;
//! - a certificate save leaves the previous certificate, no certificate, or
//!   the new one, and **never** a certificate that fails its SHA-256 check
//!   (`load_ca_cert` would report `Corrupted`);
//! - the store still accepts and returns new data afterwards.
//!
//! The suite runs with 1-byte and 4-byte flash reads.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "test-only crate: helpers outside #[test] fns must fail loudly too"
)]

use std::ops::Range;

use embassy_futures::block_on;
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash, Tear};
use storage::{
    CaCertMeta, CaSyncState, ConfigStore, MAX_STORED_CA_PEM_BYTES, ProvisioningData, StorageError,
};
use tracker_core::{DeviceConfig, TrackingMode};

const SIZE: usize = 4 * SECTOR_SIZE;

#[derive(Clone, Debug)]
enum Op {
    Config(DeviceConfig),
    Provisioning(Box<ProvisioningData>),
    Ca(&'static str, Vec<u8>),
    Sync(CaSyncState),
    ClearCa,
    ClearSync,
    ClearProvisioning,
}

fn config(version: u32) -> DeviceConfig {
    DeviceConfig {
        config_version: version,
        tracking_mode: [TrackingMode::Normal, TrackingMode::Live, TrackingMode::Eco]
            [usize::try_from(version % 3).unwrap()],
        device_id: [0xC0; 16],
        ..DeviceConfig::DEFAULT
    }
}

fn provisioning(n: u8) -> ProvisioningData {
    let token = format!("ptk_{}", format!("{n:02x}").repeat(32));
    let url = if n.is_multiple_of(2) {
        "https://api.internet-of-dogs.example"
    } else {
        "http://10.0.0.2:8080"
    };
    ProvisioningData::new([0xC0; 16], &token, url, &format!("apn{n}"), "ca.pem").unwrap()
}

fn pem(len: usize, fill: u8) -> Vec<u8> {
    let mut pem = b"-----BEGIN CERTIFICATE-----\n".to_vec();
    let end = b"\n-----END CERTIFICATE-----\n";
    while pem.len() + end.len() < len {
        pem.push(if pem.len() % 65 == 64 { b'\n' } else { fill });
    }
    pem.extend_from_slice(end);
    pem
}

fn sync_of(name: &str, pem: &[u8]) -> CaSyncState {
    CaSyncState::from_meta(&CaCertMeta::for_pem(name, pem).unwrap())
}

/// Saves, rotations, identical re-saves and removals of every record kind,
/// with enough configuration saves in between to keep the pages wrapping.
fn sequence() -> Vec<Op> {
    let small = pem(300, b'A');
    let full = pem(MAX_STORED_CA_PEM_BYTES, b'B');
    let medium = pem(1000, b'C');
    let mut ops = vec![
        Op::Config(config(1)),
        Op::Provisioning(Box::new(provisioning(0))),
        Op::Ca("ca.pem", full.clone()),
        Op::Sync(sync_of("ca.pem", &full)),
    ];
    let mut version = 2;
    let rotation = [&small, &medium, &full, &medium];
    for (round, cert) in (0_u8..).zip(rotation) {
        for _ in 0..5 {
            ops.push(Op::Config(config(version)));
            version += 1;
        }
        ops.push(Op::Provisioning(Box::new(provisioning(round + 1))));
        ops.push(Op::Ca("ca.pem", cert.clone()));
        ops.push(Op::Ca("ca.pem", cert.clone())); // identical: no write
        ops.push(Op::Sync(sync_of("ca.pem", cert)));
        for _ in 0..5 {
            ops.push(Op::Config(config(version)));
            version += 1;
        }
    }
    ops.extend([
        Op::ClearSync,
        Op::Ca("other.pem", small.clone()),
        Op::ClearCa,
        Op::Ca("ca.pem", medium),
        Op::ClearProvisioning,
        Op::Provisioning(Box::new(provisioning(9))),
    ]);
    for _ in 0..10 {
        ops.push(Op::Config(config(version)));
        version += 1;
    }
    ops
}

fn range() -> Range<u32> {
    0..u32::try_from(SIZE).unwrap()
}

/// Committed contents, read through a fresh handle.
#[derive(Clone, Debug, PartialEq)]
struct Contents {
    config: Option<DeviceConfig>,
    provisioning: Option<ProvisioningData>,
    ca: Option<(CaCertMeta, Vec<u8>)>,
    sync: Option<CaSyncState>,
}

/// Opens the store, reads every record (none may fail) and hands the flash
/// back (reads may legitimately repair an interrupted operation).
fn read<const R: usize>(flash: &mut SimNorFlash<SIZE, R>) -> Contents {
    let mut store = ConfigStore::new(flash.clone(), range()).unwrap();
    let contents = block_on(async {
        let mut pem = [0_u8; MAX_STORED_CA_PEM_BYTES];
        let ca = store
            .load_ca_cert(&mut pem)
            .await
            .expect("a certificate must load or be absent, never be corrupted")
            .map(|(meta, len)| (meta, pem[..len].to_vec()));
        Contents {
            config: store.load().await.unwrap(),
            provisioning: store.load_provisioning().await.unwrap(),
            ca,
            sync: store.load_ca_sync().await.unwrap(),
        }
    });
    assert_eq!(store.formats(), 0, "reading must never need a format");
    *flash = store.into_flash();
    contents
}

/// Applies `op` on a fresh handle (as after a boot).
fn apply<const R: usize>(flash: &mut SimNorFlash<SIZE, R>, op: &Op) -> Result<(), StorageError> {
    let mut store = ConfigStore::new(flash.clone(), range())?;
    let result = block_on(async {
        match op {
            Op::Config(config) => store.save(config).await,
            Op::Provisioning(data) => store.save_provisioning(data).await,
            Op::Ca(name, pem) => store.save_ca_cert(name, pem).await.map(|_| ()),
            Op::Sync(sync) => store.save_ca_sync(sync).await,
            Op::ClearCa => store.clear_ca_cert().await,
            Op::ClearSync => store.clear_ca_sync().await,
            Op::ClearProvisioning => store.clear_provisioning().await,
        }
    });
    assert_eq!(store.formats(), 0, "{op:?} must never need a format");
    *flash = store.into_flash();
    result
}

/// `true` if `recovered` is a state `op` could legitimately leave.
fn acceptable(pre: &Contents, post: &Contents, recovered: &Contents, op: &Op) -> bool {
    if recovered == pre || recovered == post {
        return true;
    }
    let others_kept = recovered.config == pre.config && recovered.provisioning == pre.provisioning;
    match op {
        // Old metadata removed, chunks being rewritten, new metadata not yet
        // committed: no certificate. After the commit, a mismatching sync
        // record is removed: the new certificate with the old sync record.
        Op::Ca(..) => {
            others_kept
                && ((recovered.ca.is_none() && recovered.sync == pre.sync)
                    || (recovered.ca == post.ca && recovered.sync == pre.sync))
        }
        // Metadata removed first, then the chunks.
        Op::ClearCa => others_kept && recovered.ca.is_none() && recovered.sync == pre.sync,
        _ => false,
    }
}

#[derive(Debug, Default)]
struct Report {
    operations: usize,
    cut_points: usize,
    replays: usize,
    no_write_operations: usize,
    swallowed_cuts: usize,
    max_ops_per_operation: u32,
}

fn run_suite<const R: usize>() -> Report {
    let ops = sequence();
    let mut flash = SimNorFlash::<SIZE, R>::new();
    let mut report = Report::default();

    for (index, op) in ops.iter().enumerate() {
        let pre = read(&mut flash);

        // Reference run: the post-state and the number of flash operations.
        let snapshot = flash.clone();
        let mut reference = snapshot.clone();
        let before = reference.mutating_ops();
        apply(&mut reference, op).unwrap();
        let steps = reference.mutating_ops() - before;
        let post = read(&mut reference);
        match op {
            Op::Config(config) => assert_eq!(post.config, Some(*config)),
            Op::Provisioning(data) => assert_eq!(post.provisioning, Some(**data)),
            Op::Ca(name, pem) => {
                let (meta, stored) = post.ca.clone().unwrap();
                assert_eq!((meta.name(), &stored), (*name, pem), "op {index}");
                if let Some(sync) = post.sync {
                    assert!(
                        sync.matches(&meta),
                        "op {index}: a stale sync record survived"
                    );
                }
            }
            Op::Sync(sync) => assert_eq!(post.sync, Some(*sync)),
            Op::ClearCa => assert_eq!(post.ca, None),
            Op::ClearSync => assert_eq!(post.sync, None),
            Op::ClearProvisioning => assert_eq!(post.provisioning, None),
        }
        if steps == 0 {
            report.no_write_operations += 1;
        }

        for step in 1..=steps {
            for tear in Tear::ALL {
                let mut torn = snapshot.clone();
                torn.fail_after_ops(step, tear);
                let outcome = apply(&mut torn, op);

                torn.restore_power();
                let recovered = read(&mut torn);
                if outcome.is_ok() {
                    // Only the best-effort removal of a longer previous
                    // certificate's unreferenced chunks may swallow a cut,
                    // and only after everything visible is committed.
                    assert!(
                        matches!(op, Op::Ca(..)),
                        "op {index} step {step} {tear:?}: the cut must surface"
                    );
                    assert_eq!(recovered, post, "op {index} step {step} {tear:?}");
                    report.swallowed_cuts += 1;
                }
                assert!(
                    acceptable(&pre, &post, &recovered, op),
                    "op {index} ({}) step {step}/{steps} {tear:?}:\n recovered {:?}\n pre {:?}\n post {:?}",
                    label(op),
                    summary(&recovered),
                    summary(&pre),
                    summary(&post),
                );

                // The store keeps working after the crash.
                let sentinel = config(1_000_000);
                apply(&mut torn, &Op::Config(sentinel)).unwrap();
                apply(&mut torn, &Op::Provisioning(Box::new(provisioning(42)))).unwrap();
                let after = read(&mut torn);
                assert_eq!(after.config, Some(sentinel));
                assert_eq!(after.provisioning, Some(provisioning(42)));
                report.replays += 1;
            }
            report.cut_points += 1;
        }
        report.max_ops_per_operation = report.max_ops_per_operation.max(steps);
        report.operations += 1;
        flash = reference;
    }

    assert_eq!(
        flash.stats().zero_to_one_bits,
        0,
        "the uninterrupted run never relies on raising bits without an erase"
    );
    report
}

fn label(op: &Op) -> String {
    match op {
        Op::Config(config) => format!("config v{}", config.config_version),
        Op::Provisioning(data) => format!("provisioning apn {}", data.apn()),
        Op::Ca(name, pem) => format!("CA {name} {} B", pem.len()),
        Op::Sync(sync) => format!("sync {sync}"),
        Op::ClearCa => "clear CA".to_owned(),
        Op::ClearSync => "clear sync".to_owned(),
        Op::ClearProvisioning => "clear provisioning".to_owned(),
    }
}

fn summary(contents: &Contents) -> String {
    format!(
        "config {:?}, provisioning {:?}, CA {:?}, sync {:?}",
        contents.config.map(|config| config.config_version),
        contents.provisioning.map(|data| data.apn().to_owned()),
        contents.ca.as_ref().map(|(meta, _)| meta.to_string()),
        contents.sync.map(|sync| sync.to_string()),
    )
}

fn check(report: &Report, label: &str) {
    eprintln!(
        "[config-power-loss/{label}] {} operations ({} without any write), {} cut points x {} \
         tears = {} crash replays ({} in best-effort chunk cleanup), up to {} flash ops per \
         operation",
        report.operations,
        report.no_write_operations,
        report.cut_points,
        Tear::ALL.len(),
        report.replays,
        report.swallowed_cuts,
        report.max_ops_per_operation
    );
    assert!(
        report.no_write_operations >= 4,
        "identical certificate re-saves must not write"
    );
    assert!(report.cut_points >= 280, "coverage regressed: {report:?}");
    assert!(
        report.swallowed_cuts > 0,
        "the stale-chunk cleanup after a shrinking rotation was never cut: {report:?}"
    );
    assert_eq!(report.replays, report.cut_points * Tear::ALL.len());
}

#[test]
fn every_cut_point_recovers_with_bytewise_reads() {
    let report = run_suite::<1>();
    check(&report, "read 1 B");
}

#[test]
fn every_cut_point_recovers_with_word_reads() {
    let report = run_suite::<4>();
    check(&report, "read 4 B");
}
