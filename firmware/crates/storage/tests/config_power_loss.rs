//! Power-loss fault injection against the multi-record `ConfigStore`.
//!
//! The `config` partition holds four kinds of records side by side: the
//! `DeviceConfig`, the runtime `ProvisioningData`, the CA certificate (up to
//! eight chunk records committed by a metadata record) and the modem sync
//! record. A deterministic sequence of saves, certificate rotations,
//! identical re-saves and removals runs on simulated ESP32-S3 NOR flash
//! (four 4 KiB pages, so garbage collection runs constantly). The harness
//! ([`common::run_suite`]) cuts the power at every single write or erase of
//! every operation, under each [`Tear`] mode, "reboots" and checks that:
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

mod common;

use std::fmt;

use common::{Report, Rig, config, run_suite, with_config_store};
use storage::sim_flash::{SECTOR_SIZE, SimNorFlash, Tear};
use storage::{CaCertMeta, CaSyncState, MAX_STORED_CA_PEM_BYTES, ProvisioningData, StorageError};
use tracker_core::DeviceConfig;

const SIZE: usize = 4 * SECTOR_SIZE;

/// A PEM certificate; failure messages show only its length.
#[derive(Clone, PartialEq)]
struct Pem(Vec<u8>);

impl fmt::Debug for Pem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} B", self.0.len())
    }
}

#[derive(Debug)]
enum Op {
    Config(DeviceConfig),
    Provisioning(Box<ProvisioningData>),
    Ca(&'static str, Pem),
    Sync(CaSyncState),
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

fn pem(len: usize, fill: u8) -> Pem {
    let mut pem = b"-----BEGIN CERTIFICATE-----\n".to_vec();
    let end = b"\n-----END CERTIFICATE-----\n";
    while pem.len() + end.len() < len {
        pem.push(if pem.len() % 65 == 64 { b'\n' } else { fill });
    }
    pem.extend_from_slice(end);
    Pem(pem)
}

fn sync_of(name: &str, pem: &Pem) -> CaSyncState {
    CaSyncState::from_meta(&CaCertMeta::for_pem(name, &pem.0).unwrap())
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
        Op::Ca("other.pem", small.clone()),
        Op::Ca("ca.pem", medium),
        Op::Provisioning(Box::new(provisioning(9))),
    ]);
    for _ in 0..10 {
        ops.push(Op::Config(config(version)));
        version += 1;
    }
    ops
}

/// Committed contents of the store.
#[derive(Debug, Default, PartialEq)]
struct Contents {
    config: Option<DeviceConfig>,
    provisioning: Option<ProvisioningData>,
    ca: Option<(CaCertMeta, Pem)>,
    sync: Option<CaSyncState>,
}

#[derive(Clone)]
struct Store<const R: usize>(SimNorFlash<SIZE, R>);

impl<const R: usize> Rig<SIZE, R> for Store<R> {
    type Op = Op;
    type Contents = Contents;

    fn flash(&mut self, _op: &Op) -> &mut SimNorFlash<SIZE, R> {
        &mut self.0
    }

    fn read(&mut self) -> Contents {
        with_config_store(&mut self.0, async |store| {
            let mut pem = [0_u8; MAX_STORED_CA_PEM_BYTES];
            let ca = store
                .load_ca_cert(&mut pem)
                .await
                .expect("a certificate must load or be absent, never be corrupted")
                .map(|(meta, len)| (meta, Pem(pem[..len].to_vec())));
            Contents {
                config: store.load().await.unwrap(),
                provisioning: store.load_provisioning().await.unwrap(),
                ca,
                sync: store.load_ca_sync().await.unwrap(),
            }
        })
    }

    fn apply(&mut self, op: &Op) -> Result<u32, StorageError> {
        with_config_store(&mut self.0, async |store| match op {
            Op::Config(config) => store.save(config).await,
            Op::Provisioning(data) => store.save_provisioning(data).await,
            Op::Ca(name, pem) => store.save_ca_cert(name, &pem.0).await.map(drop),
            Op::Sync(sync) => store.save_ca_sync(sync).await,
        })
        .map(|()| 0)
    }

    fn check_post(op: &Op, _pre: &Contents, post: &Contents, _evicted: u32) {
        match op {
            Op::Config(config) => assert_eq!(post.config, Some(*config)),
            Op::Provisioning(data) => assert_eq!(post.provisioning, Some(**data)),
            Op::Ca(name, pem) => {
                let (meta, stored) = post.ca.as_ref().unwrap();
                assert_eq!((meta.name(), stored), (*name, pem));
                if let Some(sync) = post.sync {
                    assert!(sync.matches(meta), "a stale sync record survived");
                }
            }
            Op::Sync(sync) => assert_eq!(post.sync, Some(*sync)),
        }
    }

    /// Old metadata removed, chunks being rewritten, new metadata not yet
    /// committed: no certificate. After the commit, a mismatching sync
    /// record is removed: the new certificate with the old sync record.
    fn may_leave(
        op: &Op,
        pre: &Contents,
        post: &Contents,
        recovered: &Contents,
        _evicted: u32,
    ) -> bool {
        matches!(op, Op::Ca(..))
            && recovered.config == pre.config
            && recovered.provisioning == pre.provisioning
            && recovered.sync == pre.sync
            && (recovered.ca.is_none() || recovered.ca == post.ca)
    }

    /// Only the best-effort removal of a longer previous certificate's
    /// unreferenced chunks.
    fn may_swallow_cut(op: &Op) -> bool {
        matches!(op, Op::Ca(..))
    }
}

fn check<const R: usize>() {
    let sentinels = [
        Op::Config(config(1_000_000)),
        Op::Provisioning(Box::new(provisioning(42))),
    ];
    let report = run_suite(Store::<R>(SimNorFlash::new()), &sequence(), &sentinels);
    check_report(&report, &format!("read {R} B"));
}

fn check_report(report: &Report, label: &str) {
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
}

#[test]
fn every_cut_point_recovers_with_bytewise_reads() {
    check::<1>();
}

#[test]
fn every_cut_point_recovers_with_word_reads() {
    check::<4>();
}
