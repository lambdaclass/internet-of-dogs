defmodule PetTracker.Domain.BatteryTest do
  @moduledoc "A port of the Gleam backend's `test/pet_tracker/domain/battery_test.gleam`."

  use ExUnit.Case, async: true

  alias PetTracker.Domain.{Battery, Time}

  defp at(seconds), do: Time.from_unix_seconds(1_767_225_600 + seconds)

  @tiers [:normal, :low, :critical]

  test "thresholds match firmware" do
    assert Battery.low_battery_pct() == 20
    assert Battery.critical_battery_pct() == 10
    assert Battery.low_exit_pct() == 25
    assert Battery.critical_exit_pct() == 15
  end

  # Tier rule (tracker-core classify_battery_tier_with_hysteresis) -------------------

  # tracker-core `classify_battery_tier`: inclusive entry thresholds.
  defp plain_tier(pct) when pct <= 10, do: :critical
  defp plain_tier(pct) when pct <= 20, do: :low
  defp plain_tier(_pct), do: :normal

  test "from normal matches plain classification" do
    Enum.each(0..100, fn pct ->
      assert Battery.next_tier(:normal, pct) == plain_tier(pct)
    end)

    assert Battery.next_tier(:normal, 21) == :normal
    assert Battery.next_tier(:normal, 20) == :low
    assert Battery.next_tier(:normal, 11) == :low
    assert Battery.next_tier(:normal, 10) == :critical
    assert Battery.next_tier(:normal, 0) == :critical
  end

  test "exit thresholds" do
    # Low -> Normal only at 25%.
    assert Battery.next_tier(:low, 24) == :low
    assert Battery.next_tier(:low, 25) == :normal
    # Low -> Critical is still immediate.
    assert Battery.next_tier(:low, 11) == :low
    assert Battery.next_tier(:low, 10) == :critical
    # Critical -> Low at 15%, Critical -> Normal at 25%.
    assert Battery.next_tier(:critical, 14) == :critical
    assert Battery.next_tier(:critical, 15) == :low
    assert Battery.next_tier(:critical, 24) == :low
    assert Battery.next_tier(:critical, 25) == :normal
    assert Battery.next_tier(:critical, 100) == :normal
  end

  test "hysteresis is monotonic in charge" do
    rank = fn
      :critical -> 0
      :low -> 1
      :normal -> 2
    end

    Enum.each(@tiers, fn previous ->
      Enum.each(0..99, fn pct ->
        assert rank.(Battery.next_tier(previous, pct)) <=
                 rank.(Battery.next_tier(previous, pct + 1))
      end)
    end)
  end

  # Decisions and alerts ------------------------------------------------------------

  defp decide(previous, pct), do: Battery.decide(previous, at(0), pct, at(30))

  test "alerts fire only when worsening" do
    assert decide(:normal, 19) == {:advance, :low, :low_battery}
    assert decide(:normal, 9) == {:advance, :critical, :critical_battery}
    assert decide(:low, 9) == {:advance, :critical, :critical_battery}
    # Staying in a tier refreshes it silently.
    assert decide(:normal, 80) == {:advance, :normal, nil}
    assert decide(:low, 19) == {:advance, :low, nil}
    assert decide(:critical, 5) == {:advance, :critical, nil}
    # Recovering never alerts.
    assert decide(:critical, 15) == {:advance, :low, nil}
    assert decide(:low, 25) == {:advance, :normal, nil}
    assert decide(:critical, 25) == {:advance, :normal, nil}
  end

  test "every transition alerts as expected" do
    Enum.each(@tiers, fn previous ->
      Enum.each(0..100, fn pct ->
        next = Battery.next_tier(previous, pct)

        expected_alert =
          case {previous, next} do
            {:normal, :low} -> :low_battery
            {:normal, :critical} -> :critical_battery
            {:low, :critical} -> :critical_battery
            {_, _} -> nil
          end

        assert decide(previous, pct) == {:advance, next, expected_alert}
      end)
    end)
  end

  test "missing reading keeps the tier" do
    assert Battery.decide(:low, at(0), nil, at(30)) == :keep
  end

  test "first reading has no prior timestamp" do
    assert Battery.decide(:normal, nil, 18, at(0)) == {:advance, :low, :low_battery}
  end

  test "stale out of order reading is ignored" do
    # The tier is known as of t=60. A late point from t=10 can neither recover
    # the tier nor raise an alert.
    late = fn prior_tier, pct -> Battery.decide(prior_tier, at(60), pct, at(10)) end
    assert late.(:low, 90) == :keep
    assert late.(:low, 5) == :keep
    assert late.(:normal, 5) == :keep
    assert late.(:critical, 50) == :keep
  end

  test "same timestamp counts as current" do
    assert Battery.decide(:normal, at(30), 20, at(30)) == {:advance, :low, :low_battery}
  end

  # Feed readings through `decide` like the ingestion pipeline does and
  # return the tier after each reading plus the alerts raised.
  defp replay(start, readings) do
    {_, tiers, alerts} =
      readings
      |> Enum.with_index()
      |> Enum.reduce({start, [], []}, fn {pct, index}, {tier, tiers, alerts} ->
        case Battery.decide(tier, at(index), pct, at(index + 1)) do
          :keep -> {tier, [tier | tiers], alerts}
          {:advance, next, nil} -> {next, [next | tiers], alerts}
          {:advance, next, raised} -> {next, [next | tiers], [{index, raised} | alerts]}
        end
      end)

    {Enum.reverse(tiers), Enum.reverse(alerts)}
  end

  test "chatter around low threshold alerts once" do
    {tiers, alerts} = replay(:normal, [21, 19, 22, 19, 21, 24, 19, 25, 19])
    assert tiers == [:normal, :low, :low, :low, :low, :low, :low, :normal, :low]
    # Only the first drop and the drop after a real recovery (25%) alert.
    assert alerts == [{1, :low_battery}, {8, :low_battery}]
  end

  test "chatter around critical threshold alerts once" do
    {tiers, alerts} = replay(:low, [11, 9, 13, 9, 12, 14, 9, 15, 9])

    assert tiers ==
             [
               :low,
               :critical,
               :critical,
               :critical,
               :critical,
               :critical,
               :critical,
               :low,
               :critical
             ]

    assert alerts == [{1, :critical_battery}, {8, :critical_battery}]
  end

  test "simulator battery script" do
    # The sequence scripts/simulate_collar.py sends.
    {_, alerts} = replay(:normal, [30, 19, 22, 19, 9])
    assert alerts == [{1, :low_battery}, {4, :critical_battery}]
  end

  # Encoding ------------------------------------------------------------------------

  test "alert message" do
    assert Battery.alert_message(:low, "Luna", 19) == "Luna battery is low (19%)"
    assert Battery.alert_message(:critical, "Luna", 9) == "Luna battery is critical (9%)"
  end

  test "tier strings" do
    assert Enum.map(@tiers, &Battery.tier_to_string/1) == ["normal", "low", "critical"]

    Enum.each(@tiers, fn tier ->
      assert Battery.tier_from_string(Battery.tier_to_string(tier)) == {:ok, tier}
    end)

    assert Battery.tier_from_string("empty") == :error
  end
end
