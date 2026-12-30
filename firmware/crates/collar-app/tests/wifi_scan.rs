//! The privacy filter and the log text of a passive Wi-Fi scan. Every
//! address here is invented.

use collar_app::wifi_scan::{
    AccessPoint, Bssid, HomeBssids, MAX_ACCESS_POINTS, MAX_HOME_BSSIDS, ScanResult, ScanTally,
    passes_privacy_filter,
};

/// A universally administered address.
const fn bssid(last: u8) -> Bssid {
    Bssid::new([0x00, 0x11, 0x22, 0x33, 0x44, last])
}

const fn ap(bssid: Bssid, channel: u8, rssi_dbm: i8) -> AccessPoint {
    AccessPoint {
        bssid,
        channel,
        rssi_dbm,
    }
}

fn add(result: &mut ScanResult, ap: AccessPoint, ssid: &str) {
    result.add(ap, ssid, ssid.len());
}

#[test]
fn locally_administered_addresses_are_dropped() {
    for first in 0..=u8::MAX {
        let address = Bssid::new([first, 0x11, 0x22, 0x33, 0x44, 0x55]);
        let local = first & 0b10 != 0;
        assert_eq!(address.is_locally_administered(), local, "{first:#04x}");
        assert_eq!(passes_privacy_filter(address, "cafe", 4), !local);
    }
}

#[test]
fn only_a_nomap_suffix_opts_out() {
    for ssid in ["home_nomap", "_nomap"] {
        assert!(!passes_privacy_filter(bssid(1), ssid, ssid.len()), "{ssid}");
    }
    for ssid in ["home", "home_nomap_5g", "nomap", "_nomap "] {
        assert!(passes_privacy_filter(bssid(1), ssid, ssid.len()), "{ssid}");
    }
}

/// `esp-radio` decodes `Pe\xf1a_nomap` (Latin-1) as `Pe`: judging by that
/// text alone would report a network that opted out.
#[test]
fn an_ssid_that_cannot_be_read_to_the_end_is_dropped() {
    assert!(!passes_privacy_filter(bssid(1), "Pe", 10));
    assert!(!passes_privacy_filter(bssid(1), "", 5));
}

#[test]
fn a_hidden_network_is_dropped() {
    assert!(!passes_privacy_filter(bssid(1), "", 0));
}

#[test]
fn counts_and_signal_range_before_and_after_the_filter() {
    let mut result = ScanResult::new();
    add(&mut result, ap(bssid(1), 1, -60), "one");
    add(&mut result, ap(bssid(2), 6, -85), "two");
    // Stronger and weaker than both, so a leak would move the range.
    add(&mut result, ap(bssid(3), 6, -20), "three_nomap");
    let hotspot = Bssid::new([0x02, 0, 0, 0, 0, 9]);
    add(&mut result, ap(hotspot, 11, -95), "phone");

    let summary = result.summary(&HomeBssids::NONE);
    assert_eq!((summary.heard, summary.kept), (4, 2));
    assert_eq!(summary.rssi_dbm, Some((-85, -60)));
    let kept: Vec<_> = result.reportable().collect();
    assert_eq!(kept, [ap(bssid(1), 1, -60), ap(bssid(2), 6, -85)]);
}

#[test]
fn an_access_point_heard_in_two_passes_counts_once_at_its_strongest() {
    let mut result = ScanResult::new();
    add(&mut result, ap(bssid(1), 4, -70), "one");
    add(&mut result, ap(bssid(1), 4, -62), "one");
    add(&mut result, ap(bssid(1), 4, -80), "one");
    assert_eq!(result.summary(&HomeBssids::NONE).heard, 1);
    assert_eq!(result.reportable().next(), Some(ap(bssid(1), 4, -62)));
}

#[test]
fn one_opted_out_sighting_keeps_the_access_point_out() {
    for ssids in [["one", "one_nomap"], ["one_nomap", "one"]] {
        let mut result = ScanResult::new();
        for ssid in ssids {
            add(&mut result, ap(bssid(1), 1, -50), ssid);
        }
        let summary = result.summary(&HomeBssids::NONE);
        assert_eq!((summary.heard, summary.kept), (1, 0), "{ssids:?}");
    }
}

#[test]
fn access_points_beyond_the_capacity_are_counted_apart() {
    let mut result = ScanResult::new();
    for index in 0..=MAX_ACCESS_POINTS {
        add(&mut result, ap(bssid(index as u8), 1, -50), "crowd");
    }
    // One already kept still finds its entry in a full list.
    add(&mut result, ap(bssid(0), 1, -40), "crowd");
    let summary = result.summary(&HomeBssids::NONE);
    assert_eq!((summary.heard, summary.overflow), (MAX_ACCESS_POINTS, 1));
    assert_eq!(summary.rssi_dbm, Some((-50, -40)));
    assert!(summary.to_string().ends_with(" overflow=1"));
}

#[test]
fn home_is_unknown_without_a_list_and_found_whatever_the_filter_says() {
    let home = HomeBssids::parse("00:11:22:33:44:07,02:00:00:00:00:09").unwrap();
    let mut result = ScanResult::new();
    assert_eq!(result.summary(&HomeBssids::NONE).home_seen, None);
    assert_eq!(result.summary(&home).home_seen, Some(false));
    add(&mut result, ap(bssid(1), 1, -50), "other");
    assert_eq!(result.summary(&home).home_seen, Some(false));

    add(&mut result, ap(bssid(7), 1, -50), "mine_nomap");
    let summary = result.summary(&home);
    assert_eq!((summary.home_seen, summary.kept), (Some(true), 1));
    assert_eq!(result.summary(&HomeBssids::NONE).home_seen, None);
}

#[test]
fn home_list_parsing() {
    assert!(HomeBssids::parse("").unwrap().is_empty());
    assert!(!HomeBssids::parse("AA:bb:0C:dD:e0:0f").unwrap().is_empty());

    let one = "00:11:22:33:44:55";
    let full = [one; MAX_HOME_BSSIDS].join(",");
    assert!(HomeBssids::parse(&full).is_some());
    assert!(HomeBssids::parse(&format!("{full},{one}")).is_none());
    for bad in [
        "00:11:22:33:44",
        "00-11-22-33-44-55",
        "00:11:22:33:44:5g",
        "00:11:22:33:44:55,",
        "00:11:22:33:44:55, 00:11:22:33:44:56",
        "00:11:22:33:44:555",
        " ",
    ] {
        assert!(HomeBssids::parse(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn home_list_parses_at_compile_time() {
    const HOME: Option<HomeBssids> = HomeBssids::parse("00:11:22:33:44:55");
    assert!(HOME.is_some());
}

#[test]
fn the_publishable_text_is_counts_and_signal_strengths_only() {
    let home = HomeBssids::parse("a4:b1:c2:d3:e5:f6").unwrap();
    let mut result = ScanResult::new();
    assert_eq!(
        result.summary(&HomeBssids::NONE).to_string(),
        "ap_before=0 ap_after=0 rssi_min=n/a rssi_max=n/a ap_ch12_13=0 home=n/a"
    );
    let address = Bssid::new([0xa4, 0xb1, 0xc2, 0xd3, 0xe5, 0xf6]);
    add(&mut result, ap(address, 13, -47), "SecretName");
    let summary = result.summary(&home);
    assert_eq!(
        summary.to_string(),
        "ap_before=1 ap_after=1 rssi_min=-47 rssi_max=-47 ap_ch12_13=1 home=yes"
    );

    // Not even through `Debug`.
    let debug = format!("{result:?} {home:?} {summary:?} {address:?}").to_lowercase();
    assert!(debug.contains("<redacted>"));
    for secret in ["a4", "b1", "164, 177", "secretname"] {
        assert!(!debug.contains(secret), "{secret} in {debug}");
    }
}

#[test]
fn a_tally_counts_what_the_decision_rules_need() {
    let home = HomeBssids::parse("00:11:22:33:44:01").unwrap();
    let mut tally = ScanTally::default();
    assert!(tally.to_string().ends_with("home_seen=n/a"));

    let mut result = ScanResult::new();
    tally.record(&result.summary(&home));
    add(&mut result, ap(bssid(1), 1, -50), "one");
    tally.record(&result.summary(&home));
    add(&mut result, ap(bssid(2), 12, -50), "two");
    tally.record(&result.summary(&home));
    tally.record_failure();
    assert_eq!(
        tally.to_string(),
        "scans=3 failed=1 two_or_more_aps=1 with_ch12_13=1 home_seen=2"
    );
}
