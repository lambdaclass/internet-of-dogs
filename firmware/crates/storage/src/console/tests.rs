//! Console tests over a RAM `ConfigStore`.

use std::borrow::ToOwned;
use std::string::String;
use std::vec::Vec;

use embassy_futures::block_on;

use super::*;
use crate::sim_flash::{SECTOR_SIZE, SimNorFlash};

type Flash = SimNorFlash<{ 16 * SECTOR_SIZE }>;

const TOKEN: &str = "ptk_8f3a9c2e7b1d4f6a0e5c9b3d7a2f8e1c4b6d0a9f3e7c2b5d8a1f4e6c9b0d3a7f";
const TOKEN_HEX: &str = "8f3a9c2e7b1d4f6a0e5c9b3d7a2f8e1c4b6d0a9f3e7c2b5d8a1f4e6c9b0d3a7f";
const ROTATED: &str = "ptk_0000000000000000000000000000000000000000000000000000000000000001";
const DEVICE: &str = "5e7a3c10-9b2d-4f61-8a07-c43e52d1960f";
const PEM: &str =
    "-----BEGIN CERTIFICATE-----\nMIIBszCCAVmgAwIBAgIUZ1\nAbCdEf==\n-----END CERTIFICATE-----\n";

struct Rig {
    store: ConfigStore<Flash>,
    pem: [u8; MAX_STORED_CA_PEM_BYTES],
    /// Everything the console ever wrote.
    transcript: String,
}

impl Rig {
    fn new() -> Self {
        Self {
            store: ConfigStore::new(Flash::new(), 0..(16 * SECTOR_SIZE) as u32).unwrap(),
            pem: [0; MAX_STORED_CA_PEM_BYTES],
            transcript: String::new(),
        }
    }
}

/// Feeds `input` to a fresh console borrowing `rig`'s buffer; returns the
/// reply and the action, and keeps the transcript.
fn session(rig: &mut Rig, inputs: &[&[u8]]) -> (String, ConsoleAction, bool) {
    let mut console = ProvisioningConsole::new(&mut rig.pem);
    let mut out = String::new();
    console.greet(&mut out);
    let mut action = ConsoleAction::Continue;
    for input in inputs {
        action = block_on(console.feed(input, &mut rig.store, &mut out));
        if action == ConsoleAction::Reboot {
            break;
        }
    }
    out += &std::format!("{console:?}");
    rig.transcript += &out;
    (out, action, console.changed())
}

fn lines(text: &str) -> Vec<u8> {
    text.replace('\n', "\r\n").into_bytes()
}

#[test]
fn full_provisioning_flow() {
    let mut rig = Rig::new();
    let script = std::format!(
        "help\nSET-DEVICE {DEVICE}\nset-token {TOKEN}\nset-url https://api.internet-of-dogs.example\n\
         set-apn iot.1nce.net\nset-ca-name isrg.pem\nbegin-ca\nsubject=CN=Test Root\n{PEM}status\nsave\nstatus\n"
    );
    let (out, action, changed) = session(&mut rig, &[&lines(&script)]);
    assert_eq!(action, ConsoleAction::Continue);
    assert!(changed);
    for expected in [
        "OK: commands",
        &std::format!("OK: device_id staged ({DEVICE})"),
        "OK: token staged (<redacted, 68 chars>)",
        "OK: backend_url staged (https://api.internet-of-dogs.example)",
        "OK: apn staged (iot.1nce.net)",
        "OK: ca_cert_name staged (isrg.pem)",
        "OK: CA certificate staged (",
        "OK: CA certificate saved (isrg.pem (",
        "OK: provisioning saved (device 5e7a3c10-9b2d-4f61-8a07-c43e52d1960f, backend https://api.internet-of-dogs.example (TLS 1.2, CA isrg.pem), APN iot.1nce.net, token <redacted, 68 chars>)",
        "stored CA: isrg.pem (",
        "not synced to the modem yet",
        "staged:  device_id -, token <unset>",
    ] {
        assert!(out.contains(expected), "missing {expected:?} in\n{out}");
    }
    assert!(!out.contains("ERR"), "{out}");

    let data = block_on(rig.store.load_provisioning()).unwrap().unwrap();
    assert_eq!(data.device_token(), TOKEN);
    assert_eq!(data.apn(), "iot.1nce.net");
    let mut pem = [0; MAX_STORED_CA_PEM_BYTES];
    let (meta, len) = block_on(rig.store.load_ca_cert(&mut pem)).unwrap().unwrap();
    assert_eq!(
        &pem[..len],
        PEM.as_bytes(),
        "headers before BEGIN skipped, LF endings"
    );
    assert_eq!(meta.name(), "isrg.pem");
    assert_eq!(
        block_on(rig.store.ca_sync_status("isrg.pem")),
        Ok(CaSyncStatus::NeedsSync(meta))
    );
    assert!(!rig.transcript.contains(TOKEN_HEX));
}

#[test]
fn token_rotation_merges_over_the_stored_record() {
    let mut rig = Rig::new();
    let first = std::format!(
        "set-device {DEVICE}\nset-token {TOKEN}\nset-url http://10.0.0.2:8080\nsave\n"
    );
    let (out, _, _) = session(&mut rig, &[first.as_bytes()]);
    assert!(
        out.contains("(plain HTTP: development only), APN network-assigned"),
        "{out}"
    );

    let rotate = std::format!("set-token {ROTATED}\nsave\nreboot\nstatus\n");
    let (out, action, changed) = session(&mut rig, &[rotate.as_bytes()]);
    assert_eq!(action, ConsoleAction::Reboot);
    assert!(changed);
    assert!(out.contains("OK: provisioning saved"), "{out}");
    assert!(out.contains("OK: rebooting"), "{out}");
    assert!(
        !out.contains("OK: status"),
        "input after reboot is not processed"
    );
    let data = block_on(rig.store.load_provisioning()).unwrap().unwrap();
    assert_eq!(data.device_token(), ROTATED);
    assert_eq!(
        data.backend_url(),
        "http://10.0.0.2:8080",
        "kept from the stored record"
    );
    assert!(!rig.transcript.contains(&ROTATED[4..]));
}

#[test]
fn save_refuses_incomplete_or_inconsistent_records() {
    let mut rig = Rig::new();
    let cases: [(&str, &str); 5] = [
        ("save\n", "OK: nothing staged"),
        (
            "set-url https://a.example\nsave\n",
            "ERR: cannot save: device_id is required",
        ),
        (
            "set-device 5e7a3c10-9b2d-4f61-8a07-c43e52d1960f\nset-url https://a.example\nsave\n",
            "ERR: cannot save: device_token is required",
        ),
        (
            "set-device 5e7a3c10-9b2d-4f61-8a07-c43e52d1960f\nset-token ptk_0000000000000000000000000000000000000000000000000000000000000002\nset-url https://a.example\nsave\n",
            "ERR: cannot save: ca_cert_name is required with an https:// backend_url",
        ),
        (
            "set-device 5e7a3c10-9b2d-4f61-8a07-c43e52d1960f\nset-token ptk_0000000000000000000000000000000000000000000000000000000000000002\nset-url http://a.example\nbegin-ca\n-----BEGIN CERTIFICATE-----\nAA\n-----END CERTIFICATE-----\nsave\n",
            "ERR: cannot save: ca_cert_name is required",
        ),
    ];
    for (script, expected) in cases {
        let (out, _, changed) = session(&mut rig, &[script.as_bytes()]);
        assert!(out.contains(expected), "{script:?}: {out}");
        assert!(!changed, "{script:?}");
        assert_eq!(block_on(rig.store.load_provisioning()), Ok(None));
    }
    assert_eq!(
        rig.store.into_flash().mutating_ops(),
        0,
        "nothing was written"
    );
}

#[test]
fn line_handling_and_errors() {
    let mut rig = Rig::new();
    let long = [b'x'; LINE_CAPACITY + 1];
    let (out, _, _) = session(
        &mut rig,
        &[
            b"hel",
            b"p\r",
            b"\nbogus command\n",
            &long,
            b"\nstatuz\x08s\n",
            b"\xff\xfe\n",
            b"set-url\nset-apn a b\nset-ca-name ../x\nset-device nope\nwipe\n",
            b"begin-ca\n-----BEGIN CERTIFICATE-----\nAAAA\ncancel\n",
            b"set-apn -\nset-ca-name -\nset-url http://h\n",
        ],
    );
    let count = |needle: &str| out.matches(needle).count();
    assert_eq!(
        count("OK: commands"),
        1,
        "split input, CRLF counted once\n{out}"
    );
    assert_eq!(count("ERR: unknown command; type `help`"), 1, "{out}");
    assert!(!out.contains("bogus"), "rejected input is not echoed");
    assert!(
        out.contains("ERR: line discarded (longer than 256 bytes)"),
        "{out}"
    );
    assert_eq!(count("OK: status"), 1, "backspace edits the line\n{out}");
    assert!(
        out.contains("ERR: line discarded (not valid UTF-8)"),
        "{out}"
    );
    assert!(out.contains("ERR: backend_url must be"), "{out}");
    assert!(out.contains("ERR: apn must be"), "{out}");
    assert!(out.contains("ERR: ca_cert_name must be"), "{out}");
    assert!(out.contains("ERR: device_id must be"), "{out}");
    assert!(out.contains("type `wipe confirm`"), "{out}");
    assert!(
        out.contains("OK: CA capture cancelled, nothing staged"),
        "{out}"
    );
    assert!(out.contains("OK: apn staged (network-assigned)"), "{out}");
    assert!(
        out.contains("OK: ca_cert_name cleared (http:// only)"),
        "{out}"
    );
    assert!(
        out.contains("note: plain HTTP is for development only"),
        "{out}"
    );
    assert!(
        out.lines().all(|line| line.is_empty()
            || line.starts_with("OK:")
            || line.starts_with("ERR:")
            || line.starts_with("  ")
            || line.starts_with("ProvisioningConsole")),
        "{out}"
    );
}

#[test]
fn a_dash_clears_the_optional_values_but_is_not_a_url() {
    let mut rig = Rig::new();
    let (out, _, _) = session(&mut rig, &[b"set-url -\nset-apn -\nset-ca-name -\n"]);
    // Between the greeting and the staged-value summary.
    let replies: Vec<_> = out.lines().skip(1).take(3).collect();
    assert_eq!(
        replies,
        [
            "ERR: backend_url must be `https://host[:port]` or `http://host[:port]`: printable \
             ASCII without quotes or backslashes, no path, at most 128 bytes; nothing staged",
            "OK: apn staged (network-assigned)",
            "OK: ca_cert_name cleared (http:// only)",
        ]
    );
}

#[test]
fn oversized_and_invalid_certificates_are_refused() {
    let mut rig = Rig::new();
    let mut script = String::from("begin-ca\n-----BEGIN CERTIFICATE-----\n");
    for _ in 0..60 {
        script += &"A".repeat(64);
        script.push('\n');
    }
    script += "-----END CERTIFICATE-----\nstatus\n";
    let (out, _, _) = session(&mut rig, &[script.as_bytes()]);
    assert!(
        out.contains("ERR: certificate exceeds 3072 bytes; CA capture aborted"),
        "{out}"
    );
    assert!(
        out.contains("ERR: unknown command"),
        "lines after the abort are commands again"
    );
    assert!(out.contains("CA PEM -"), "{out}");

    // A capture interrupted by an overlong line is aborted too.
    let long = [b'B'; LINE_CAPACITY + 10];
    let (out, _, _) = session(
        &mut rig,
        &[b"begin-ca\n-----BEGIN CERTIFICATE-----\n", &long, b"\n"],
    );
    assert!(out.contains("CA capture aborted, nothing staged"), "{out}");
}

#[test]
fn wipe_needs_confirmation() {
    let mut rig = Rig::new();
    let script = std::format!(
        "set-device {DEVICE}\nset-token {TOKEN}\nset-url http://h\nsave\nwipe\nwipe please\n"
    );
    let (out, _, _) = session(&mut rig, &[script.as_bytes()]);
    assert_eq!(out.matches("type `wipe confirm`").count(), 2, "{out}");
    assert!(block_on(rig.store.load_provisioning()).unwrap().is_some());

    let (out, _, changed) = session(&mut rig, &[b"WIPE CONFIRM\n"]);
    assert!(out.contains("OK: config partition wiped"), "{out}");
    assert!(changed);
    assert_eq!(block_on(rig.store.load_provisioning()), Ok(None));
}

#[test]
fn the_token_never_comes_back_out() {
    let mut rig = Rig::new();
    let bad_tokens = [
        std::format!("{TOKEN}0"),
        TOKEN.to_uppercase(),
        TOKEN.replace("ptk_", "ptx_"),
        TOKEN_HEX.to_owned(),
        TOKEN[..60].to_owned(),
    ];
    let mut script = String::new();
    for bad in &bad_tokens {
        script += &std::format!("set-token {bad}\nset-token {bad} extra\n");
    }
    for command in [
        "set-device",
        "set-url",
        "set-apn",
        "set-ca-name",
        "status",
        "save",
        "wipe",
        "help",
        "begin-ca\ncancel\nx",
        "",
    ] {
        for value in [TOKEN, TOKEN_HEX] {
            script += &std::format!("{command} {value}\n{value}\n");
            script += &std::format!("set-url https://{value}.example\n");
            script += &std::format!("set-url http://{TOKEN_HEX}\n");
        }
    }
    script += &std::format!(
        "set-device {DEVICE}\nset-token {TOKEN}\nset-url https://a.example\nset-ca-name ca.pem\n\
         status\nsave\nstatus\nset-token {TOKEN}\nstatus\nsave\nreboot\n"
    );
    let (out, action, _) = session(&mut rig, &[script.as_bytes()]);
    assert_eq!(action, ConsoleAction::Reboot);
    assert!(
        out.contains("OK: token staged (<redacted, 68 chars>)"),
        "{out}"
    );
    assert!(out.contains("OK: provisioning saved"), "{out}");
    assert!(out.contains("looks like a device token"), "{out}");
    for secret in [TOKEN, TOKEN_HEX] {
        assert!(
            !rig.transcript.contains(secret),
            "token leaked:\n{}",
            rig.transcript
        );
    }
    // Every bad token was refused.
    assert_eq!(
        block_on(rig.store.load_provisioning())
            .unwrap()
            .unwrap()
            .device_token(),
        TOKEN
    );
}

#[test]
fn status_prints_the_firmware_line_only_when_given() {
    let mut rig = Rig::new();
    let (out, _, _) = session(&mut rig, &[&lines("status\n")]);
    assert!(!out.contains("firmware:"), "{out}");

    let mut console = ProvisioningConsole::new(&mut rig.pem)
        .with_firmware_info("v0.1.0 on app1 (seq 2 -> app1, Valid)");
    let mut out = String::new();
    block_on(console.feed(&lines("status\n"), &mut rig.store, &mut out));
    assert!(
        out.contains("OK: status\r\n  firmware: v0.1.0 on app1 (seq 2 -> app1, Valid)\r\n"),
        "{out}"
    );
}
