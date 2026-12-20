defmodule PetTracker.Domain.GeofenceTest do
  @moduledoc """
  A port of the Gleam backend's `test/pet_tracker/domain/geofence_test.gleam`.

  `pet_tracker/domain/polygon` is not ported yet, so the polygon property test
  is ported only for its `geofence.decide` half (see
  `polygon_alerts_match_reference_model_property_test` below).
  """

  use ExUnit.Case, async: true

  import Bitwise

  alias PetTracker.Domain.{Geofence, Time, Uuid}

  defp at(seconds), do: Time.from_unix_seconds(1_767_225_600 + seconds)

  test "first observation records state without alert" do
    assert Geofence.decide(nil, true, at(0)) == :record_initial
    assert Geofence.decide(nil, false, at(0)) == :record_initial
  end

  test "inside to inside has no alert" do
    prior = %{is_inside: true, updated_at: at(0)}
    assert Geofence.decide(prior, true, at(30)) == {:advance, nil}
  end

  test "inside to outside raises exit alert" do
    prior = %{is_inside: true, updated_at: at(0)}
    assert Geofence.decide(prior, false, at(30)) == {:advance, :exited_safe_zone}
  end

  test "outside to outside has no alert" do
    prior = %{is_inside: false, updated_at: at(0)}
    assert Geofence.decide(prior, false, at(30)) == {:advance, nil}
  end

  test "outside to inside raises enter alert" do
    prior = %{is_inside: false, updated_at: at(0)}
    assert Geofence.decide(prior, true, at(30)) == {:advance, :entered_safe_zone}
  end

  test "same timestamp counts as current" do
    prior = %{is_inside: true, updated_at: at(30)}
    assert Geofence.decide(prior, false, at(30)) == {:advance, :exited_safe_zone}
  end

  test "out of order point is ignored" do
    # The device is known to be outside as of t=60. A late point from t=10 that
    # was inside must neither overwrite the state nor raise "entered".
    prior = %{is_inside: false, updated_at: at(60)}
    assert Geofence.decide(prior, true, at(10)) == :ignore_stale
    assert Geofence.decide(prior, false, at(10)) == :ignore_stale
  end

  test "status_to_json rounds distance" do
    assert {:ok, zone_id} = Uuid.parse("11111111-2222-4333-8444-555555555555")

    status = %{safe_zone_id: zone_id, name: "Home Yard", inside: true, distance_m: 12.34567}

    assert Jason.encode!(Geofence.status_to_json(status)) ==
             ~s({"safe_zone_id":"11111111-2222-4333-8444-555555555555","name":"Home Yard","inside":true,"distance_m":12.35})
  end

  # Property: polygons keep the out-of-order-safe state machine ---------------------
  #
  # Random point sequences (interior, concave notch, exterior and boundary
  # points; out-of-order and duplicate timestamps) are fed through
  # `polygon.contains` and `geofence.decide` the way ingestion applies them.
  # The alerts must equal those of a reference model that knows each point's
  # region by construction: a point is applied when no earlier applied point
  # is newer, and every change of inside/outside between consecutive applied
  # points is an alert.
  #
  # Partial port: `polygon` is not ported in this PR, so the fixtures
  # (`polygon.validate` of concave L/U rings, Buenos Aires and antimeridian
  # frames) and the per-point check `polygon.contains(...) ==
  # expected_inside(region)` are skipped. Each point's inside/outside status is
  # the one that check pins (`expected_inside(region)`). Coordinate sampling
  # draws exactly three values from the generator in every region (`pick` plus
  # two `uniform` in a rectangle; `pick`, `below(4)` and `uniform` on the
  # boundary), so those draws are consumed unused and the region and timestamp
  # sequences, hence the totals below, are the Gleam test's.

  # A deterministic 64-bit linear congruential generator; the state is an
  # integer.
  defp next_bits(rng) do
    state =
      band(rng * 6_364_136_223_846_793_005 + 1_442_695_040_888_963_407, 0xFFFFFFFFFFFFFFFF)

    # The high 53 bits: the low bits of an LCG have short periods.
    {bsr(state, 11), state}
  end

  defp below(rng, bound) do
    {bits, rng} = next_bits(rng)
    {rem(bits, bound), rng}
  end

  # `sample(rng, fixture, region)` without the geometry: the three draws that
  # pick a point in the region.
  defp skip_coordinate_draws(rng) do
    {_, rng} = next_bits(rng)
    {_, rng} = next_bits(rng)
    {_, rng} = next_bits(rng)
    rng
  end

  defp expected_inside(region) when region in [:interior, :boundary], do: true
  defp expected_inside(region) when region in [:notch, :exterior], do: false

  # `clock` is the newest timestamp issued so far, in seconds.
  defp samples(rng, count) do
    {_, samples, rng} =
      Enum.reduce(0..(count - 1)//1, {0, [], rng}, fn index, {clock, samples, rng} ->
        {roll, rng} = below(rng, 100)

        region =
          cond do
            roll < 35 -> :interior
            roll < 55 -> :notch
            roll < 75 -> :exterior
            true -> :boundary
          end

        rng = skip_coordinate_draws(rng)
        {roll, rng} = below(rng, 100)
        {step, rng} = below(rng, 120)

        {seconds, clock} =
          cond do
            # Late delivery: older than the newest point.
            roll < 20 -> {clock - 1 - step, clock}
            # The same timestamp as the newest point.
            roll < 30 -> {clock, clock}
            true -> {clock + 1 + rem(step, 60), clock + 1 + rem(step, 60)}
          end

        point = %{index: index, at: at(seconds), region: region}
        {clock, [point | samples], rng}
      end)

    {Enum.reverse(samples), rng}
  end

  # What ingestion does with each point, in delivery order.
  defp decided_alerts(points) do
    {_, alerts} =
      Enum.reduce(points, {nil, []}, fn point, {state, alerts} = acc ->
        # Gleam: `polygon.contains(fixture.polygon, lat:, lng:)`, asserted to
        # equal this.
        inside = expected_inside(point.region)
        stored = %{is_inside: inside, updated_at: point.at}

        case Geofence.decide(state, inside, point.at) do
          :ignore_stale -> acc
          :record_initial -> {stored, alerts}
          {:advance, nil} -> {stored, alerts}
          {:advance, alert_type} -> {stored, [{point.index, alert_type} | alerts]}
        end
      end)

    Enum.reverse(alerts)
  end

  defp reference_alerts(points) do
    applied =
      points
      |> Enum.reduce([], fn point, applied ->
        newer_applied = Enum.any?(applied, fn earlier -> earlier.at > point.at end)
        if newer_applied, do: applied, else: [point | applied]
      end)
      |> Enum.reverse()

    applied
    |> Enum.chunk_every(2, 1, :discard)
    |> Enum.flat_map(fn [before, after_] ->
      case {expected_inside(before.region), expected_inside(after_.region)} do
        {true, false} -> [{after_.index, :exited_safe_zone}]
        {false, true} -> [{after_.index, :entered_safe_zone}]
        {_, _} -> []
      end
    end)
  end

  # One trial: returns the totals with this trial's alerts, late points and
  # boundary points added.
  defp trial({{alerts, stale, boundary}, rng}) do
    # Gleam picks fixture `trial % 8` here; only its geometry depends on it.
    {extra, rng} = below(rng, 21)
    {points, rng} = samples(rng, 30 + extra)
    decided = decided_alerts(points)
    assert decided == reference_alerts(points), "alerts differ from the reference model"

    late =
      points
      |> Enum.with_index()
      |> Enum.count(fn {point, index} ->
        points |> Enum.take(index) |> Enum.any?(fn earlier -> earlier.at > point.at end)
      end)

    on_edge = Enum.count(points, fn point -> point.region == :boundary end)
    {{alerts + length(decided), stale + late, boundary + on_edge}, rng}
  end

  test "polygon alerts match reference model property" do
    trials = 240

    {totals, _} =
      Enum.reduce(0..(trials - 1)//1, {{0, 0, 0}, 0x5EED_B3}, fn _trial, acc -> trial(acc) end)

    # The generator must exercise every case it claims to.
    {alerts, stale, boundary} = totals
    assert alerts > 1000
    assert stale > 1000
    assert boundary > 1000
  end
end
