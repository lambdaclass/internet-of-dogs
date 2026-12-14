import gleam/int
import gleam/list
import gleam/option.{None, Some}
import gleam/time/timestamp
import pet_tracker/domain/alert
import pet_tracker/domain/battery.{Advance, Critical, Keep, Low, Normal}

fn at(seconds: Int) -> timestamp.Timestamp {
  timestamp.from_unix_seconds(1_767_225_600 + seconds)
}

const tiers = [Normal, Low, Critical]

pub fn thresholds_match_firmware_test() {
  assert battery.low_battery_pct == 20
  assert battery.critical_battery_pct == 10
  assert battery.low_exit_pct == 25
  assert battery.critical_exit_pct == 15
}

// Tier rule (tracker-core classify_battery_tier_with_hysteresis) -------------------

/// tracker-core `classify_battery_tier`: inclusive entry thresholds.
fn plain_tier(pct: Int) -> battery.BatteryTier {
  case pct {
    _ if pct <= 10 -> Critical
    _ if pct <= 20 -> Low
    _ -> Normal
  }
}

pub fn from_normal_matches_plain_classification_test() {
  inclusive_range(0, 100)
  |> list.each(fn(pct) {
    assert battery.next_tier(Normal, pct) == plain_tier(pct)
  })
  assert battery.next_tier(Normal, 21) == Normal
  assert battery.next_tier(Normal, 20) == Low
  assert battery.next_tier(Normal, 11) == Low
  assert battery.next_tier(Normal, 10) == Critical
  assert battery.next_tier(Normal, 0) == Critical
}

pub fn exit_thresholds_test() {
  // Low -> Normal only at 25%.
  assert battery.next_tier(Low, 24) == Low
  assert battery.next_tier(Low, 25) == Normal
  // Low -> Critical is still immediate.
  assert battery.next_tier(Low, 11) == Low
  assert battery.next_tier(Low, 10) == Critical
  // Critical -> Low at 15%, Critical -> Normal at 25%.
  assert battery.next_tier(Critical, 14) == Critical
  assert battery.next_tier(Critical, 15) == Low
  assert battery.next_tier(Critical, 24) == Low
  assert battery.next_tier(Critical, 25) == Normal
  assert battery.next_tier(Critical, 100) == Normal
}

pub fn hysteresis_is_monotonic_in_charge_test() {
  let rank = fn(tier) {
    case tier {
      Critical -> 0
      Low -> 1
      Normal -> 2
    }
  }
  list.each(tiers, fn(previous) {
    inclusive_range(0, 99)
    |> list.each(fn(pct) {
      assert rank(battery.next_tier(previous, pct))
        <= rank(battery.next_tier(previous, pct + 1))
    })
  })
}

// Decisions and alerts ------------------------------------------------------------

fn decide(previous: battery.BatteryTier, pct: Int) -> battery.Decision {
  battery.decide(
    prior_tier: previous,
    prior_updated_at: Some(at(0)),
    battery_pct: Some(pct),
    recorded_at: at(30),
  )
}

pub fn alerts_fire_only_when_worsening_test() {
  assert decide(Normal, 19) == Advance(tier: Low, alert: Some(alert.LowBattery))
  assert decide(Normal, 9)
    == Advance(tier: Critical, alert: Some(alert.CriticalBattery))
  assert decide(Low, 9)
    == Advance(tier: Critical, alert: Some(alert.CriticalBattery))
  // Staying in a tier refreshes it silently.
  assert decide(Normal, 80) == Advance(tier: Normal, alert: None)
  assert decide(Low, 19) == Advance(tier: Low, alert: None)
  assert decide(Critical, 5) == Advance(tier: Critical, alert: None)
  // Recovering never alerts.
  assert decide(Critical, 15) == Advance(tier: Low, alert: None)
  assert decide(Low, 25) == Advance(tier: Normal, alert: None)
  assert decide(Critical, 25) == Advance(tier: Normal, alert: None)
}

pub fn every_transition_alerts_as_expected_test() {
  list.each(tiers, fn(previous) {
    inclusive_range(0, 100)
    |> list.each(fn(pct) {
      let next = battery.next_tier(previous, pct)
      let expected_alert = case previous, next {
        Normal, Low -> Some(alert.LowBattery)
        Normal, Critical | Low, Critical -> Some(alert.CriticalBattery)
        _, _ -> None
      }
      assert decide(previous, pct) == Advance(tier: next, alert: expected_alert)
    })
  })
}

pub fn missing_reading_keeps_the_tier_test() {
  assert battery.decide(
      prior_tier: Low,
      prior_updated_at: Some(at(0)),
      battery_pct: None,
      recorded_at: at(30),
    )
    == Keep
}

pub fn first_reading_has_no_prior_timestamp_test() {
  assert battery.decide(
      prior_tier: Normal,
      prior_updated_at: None,
      battery_pct: Some(18),
      recorded_at: at(0),
    )
    == Advance(tier: Low, alert: Some(alert.LowBattery))
}

pub fn stale_out_of_order_reading_is_ignored_test() {
  // The tier is known as of t=60. A late point from t=10 can neither recover
  // the tier nor raise an alert.
  let late = fn(prior_tier, pct) {
    battery.decide(
      prior_tier:,
      prior_updated_at: Some(at(60)),
      battery_pct: Some(pct),
      recorded_at: at(10),
    )
  }
  assert late(Low, 90) == Keep
  assert late(Low, 5) == Keep
  assert late(Normal, 5) == Keep
  assert late(Critical, 50) == Keep
}

pub fn same_timestamp_counts_as_current_test() {
  assert battery.decide(
      prior_tier: Normal,
      prior_updated_at: Some(at(30)),
      battery_pct: Some(20),
      recorded_at: at(30),
    )
    == Advance(tier: Low, alert: Some(alert.LowBattery))
}

/// Feed readings through `decide` like the ingestion pipeline does and
/// return the tier after each reading plus the alerts raised.
fn replay(
  start: battery.BatteryTier,
  readings: List(Int),
) -> #(List(battery.BatteryTier), List(#(Int, alert.AlertType))) {
  let #(_, tiers, alerts) =
    list.index_fold(readings, #(start, [], []), fn(acc, pct, index) {
      let #(tier, tiers, alerts) = acc
      case
        battery.decide(
          prior_tier: tier,
          prior_updated_at: Some(at(index)),
          battery_pct: Some(pct),
          recorded_at: at(index + 1),
        )
      {
        Keep -> #(tier, [tier, ..tiers], alerts)
        Advance(tier: next, alert: None) -> #(next, [next, ..tiers], alerts)
        Advance(tier: next, alert: Some(raised)) -> #(next, [next, ..tiers], [
          #(index, raised),
          ..alerts
        ])
      }
    })
  #(list.reverse(tiers), list.reverse(alerts))
}

pub fn chatter_around_low_threshold_alerts_once_test() {
  let #(tiers, alerts) = replay(Normal, [21, 19, 22, 19, 21, 24, 19, 25, 19])
  assert tiers == [Normal, Low, Low, Low, Low, Low, Low, Normal, Low]
  // Only the first drop and the drop after a real recovery (25%) alert.
  assert alerts == [#(1, alert.LowBattery), #(8, alert.LowBattery)]
}

pub fn chatter_around_critical_threshold_alerts_once_test() {
  let #(tiers, alerts) = replay(Low, [11, 9, 13, 9, 12, 14, 9, 15, 9])
  assert tiers
    == [
      Low,
      Critical,
      Critical,
      Critical,
      Critical,
      Critical,
      Critical,
      Low,
      Critical,
    ]
  assert alerts == [#(1, alert.CriticalBattery), #(8, alert.CriticalBattery)]
}

pub fn simulator_battery_script_test() {
  // The sequence scripts/simulate_collar.py sends.
  let #(_, alerts) = replay(Normal, [30, 19, 22, 19, 9])
  assert alerts == [#(1, alert.LowBattery), #(4, alert.CriticalBattery)]
}

// Encoding ------------------------------------------------------------------------

pub fn alert_message_test() {
  assert battery.alert_message(Low, device_name: "Luna", battery_pct: 19)
    == "Luna battery is low (19%)"
  assert battery.alert_message(Critical, device_name: "Luna", battery_pct: 9)
    == "Luna battery is critical (9%)"
}

pub fn tier_strings_test() {
  assert list.map(tiers, battery.tier_to_string)
    == ["normal", "low", "critical"]
  list.each(tiers, fn(tier) {
    assert battery.tier_from_string(battery.tier_to_string(tier)) == Ok(tier)
  })
  assert battery.tier_from_string("empty") == Error(Nil)
}

/// `[from, from + 1, ..., to]`.
fn inclusive_range(from: Int, to: Int) -> List(Int) {
  int.range(from: to, to: from - 1, with: [], run: list.prepend)
}
