defmodule PetTracker.Domain.GeofenceTest do
  @moduledoc """
  A port of the Gleam backend's `test/pet_tracker/domain/geofence_test.gleam`.
  Every Gleam test is ported, including the randomized polygon property test
  with the same seeded generator (see
  `polygon_alerts_match_reference_model_property_test` below).
  """

  use ExUnit.Case, async: true

  import Bitwise

  alias PetTracker.Domain.{Geofence, Polygon, Time, Uuid}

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
  # `Polygon.contains?` and `Geofence.decide` the way ingestion applies them.
  # The alerts must equal those of a reference model that knows each point's
  # region by construction: a point is applied when no earlier applied point
  # is newer, and every change of inside/outside between consecutive applied
  # points is an alert.
  #
  # The generator is the Gleam test's 64-bit LCG with the same seed, so every
  # trial draws the same fixtures, coordinates and timestamps.

  # A deterministic 64-bit linear congruential generator; the state is an
  # integer.
  defp next_bits(rng) do
    state =
      band(rng * 6_364_136_223_846_793_005 + 1_442_695_040_888_963_407, 0xFFFFFFFFFFFFFFFF)

    # The high 53 bits: the low bits of an LCG have short periods.
    {bsr(state, 11), state}
  end

  defp uniform(rng, low, high) do
    {bits, rng} = next_bits(rng)
    unit = bits / 9_007_199_254_740_992.0
    {low + unit * (high - low), rng}
  end

  defp below(rng, bound) do
    {bits, rng} = next_bits(rng)
    {rem(bits, bound), rng}
  end

  defp pick(rng, items) do
    {index, rng} = below(rng, length(items))
    {Enum.at(items, index), rng}
  end

  # Gleam's `float.min`/`float.max`: the second argument on a tie.
  defp fmin(a, b), do: if(a < b, do: a, else: b)
  defp fmax(a, b), do: if(a > b, do: a, else: b)

  # Gleam's `list.window_by_2`.
  defp window_by_2(list), do: Enum.zip(list, Enum.drop(list, 1))

  # A rectangle (`%{min_lat, max_lat, min_x, max_x}`) is in latitude and
  # planar longitude `x` (shifted to 0..360 for rings across the
  # antimeridian). A region is `:interior`, `:notch`, `:exterior` or
  # `:boundary`. A frame (`%{lat, x, unit}`) gives coordinates in units of
  # `unit` degrees from (`lat`, `x`).

  defp wrap(x) when x > 180.0, do: x - 360.0
  defp wrap(x), do: x

  defp rect(frame, {lat0, lat1}, {x0, x1}) do
    %{
      min_lat: frame.lat + lat0 * frame.unit,
      max_lat: frame.lat + lat1 * frame.unit,
      min_x: frame.x + x0 * frame.unit,
      max_x: frame.x + x1 * frame.unit
    }
  end

  # Rectangles around a `height` x `width` bounding box, 0.05 units away.
  defp around(frame, height, width) do
    [
      rect(frame, {-2.0, -0.05}, {-2.0, width + 2.0}),
      rect(frame, {height + 0.05, height + 2.0}, {-2.0, width + 2.0}),
      rect(frame, {-2.0, height + 2.0}, {-2.0, -0.05}),
      rect(frame, {-2.0, height + 2.0}, {width + 0.05, width + 2.0})
    ]
  end

  # `units` is the counter-clockwise open ring as {lat, x} units. `ring` is
  # the closed ring as {lat, x}, in the order given to `Polygon.validate/1`.
  defp fixture(name, frame, units, clockwise, interior, notch, exterior) do
    open =
      Enum.map(units, fn {lat, x} -> {frame.lat + lat * frame.unit, frame.x + x * frame.unit} end)

    [first | _] = open
    closed = open ++ [first]
    ring = if clockwise, do: Enum.reverse(closed), else: closed

    # For x in (180, 360), x - 360 and its shift back by +360 are exact
    # (Sterbenz), so the polygon sees exactly these planar coordinates.
    assert {:ok, validated} =
             Polygon.validate(Enum.map(ring, fn {lat, x} -> %{lat: lat, lng: wrap(x)} end))

    %{
      name: name,
      polygon: validated,
      ring: ring,
      interior: interior,
      notch: notch,
      exterior: exterior
    }
  end

  defp l_fixture(name, frame, clockwise) do
    fixture(
      name,
      frame,
      [{0.0, 0.0}, {0.0, 4.0}, {1.5, 4.0}, {1.5, 1.5}, {4.0, 1.5}, {4.0, 0.0}],
      clockwise,
      [
        rect(frame, {0.05, 1.45}, {0.05, 3.95}),
        rect(frame, {0.05, 3.95}, {0.05, 1.45})
      ],
      [rect(frame, {1.55, 3.95}, {1.55, 3.95})],
      around(frame, 4.0, 4.0)
    )
  end

  defp u_fixture(name, frame, clockwise) do
    fixture(
      name,
      frame,
      [
        {0.0, 0.0},
        {0.0, 5.0},
        {4.0, 5.0},
        {4.0, 3.5},
        {1.5, 3.5},
        {1.5, 1.5},
        {4.0, 1.5},
        {4.0, 0.0}
      ],
      clockwise,
      [
        rect(frame, {0.05, 1.45}, {0.05, 4.95}),
        rect(frame, {0.05, 3.95}, {0.05, 1.45}),
        rect(frame, {0.05, 3.95}, {3.55, 4.95})
      ],
      [rect(frame, {1.55, 3.99}, {1.55, 3.45})],
      around(frame, 4.0, 5.0)
    )
  end

  defp fixtures do
    buenos_aires = %{lat: -34.6, x: -58.38, unit: 0.001}
    # Both Fiji frames put the notch across 180.
    fiji_l = %{lat: -17.0, x: 179.8, unit: 0.1}
    fiji_u = %{lat: -17.0, x: 179.75, unit: 0.1}

    [
      l_fixture("concave L, counter-clockwise", buenos_aires, false),
      l_fixture("concave L, clockwise", buenos_aires, true),
      u_fixture("concave U, counter-clockwise", buenos_aires, false),
      u_fixture("concave U, clockwise", buenos_aires, true),
      l_fixture("antimeridian L, counter-clockwise", fiji_l, false),
      l_fixture("antimeridian L, clockwise", fiji_l, true),
      u_fixture("antimeridian U, counter-clockwise", fiji_u, false),
      u_fixture("antimeridian U, clockwise", fiji_u, true)
    ]
  end

  defp in_rect(rng, rects) do
    {area, rng} = pick(rng, rects)
    {lat, rng} = uniform(rng, area.min_lat, area.max_lat)
    {x, rng} = uniform(rng, area.min_x, area.max_x)
    {{lat, x}, rng}
  end

  # A vertex, or a point on an edge. Every fixture edge is axis-aligned, so
  # one coordinate is exactly the edge's and the point lies exactly on it.
  defp on_boundary(rng, ring) do
    {{a, b}, rng} = pick(rng, window_by_2(ring))
    {choice, rng} = below(rng, 4)
    {t, rng} = uniform(rng, 0.0, 1.0)

    between = fn from, to ->
      value = from + t * (to - from)
      fmin(fmax(value, fmin(from, to)), fmax(from, to))
    end

    case choice do
      0 -> {a, rng}
      _ -> {{between.(elem(a, 0), elem(b, 0)), between.(elem(a, 1), elem(b, 1))}, rng}
    end
  end

  defp sample(rng, fixture, :interior), do: in_rect(rng, fixture.interior)
  defp sample(rng, fixture, :notch), do: in_rect(rng, fixture.notch)
  defp sample(rng, fixture, :exterior), do: in_rect(rng, fixture.exterior)
  defp sample(rng, fixture, :boundary), do: on_boundary(rng, fixture.ring)

  defp expected_inside(region) when region in [:interior, :boundary], do: true
  defp expected_inside(region) when region in [:notch, :exterior], do: false

  # `clock` is the newest timestamp issued so far, in seconds.
  defp samples(rng, fixture, count) do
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

        {{lat, x}, rng} = sample(rng, fixture, region)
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

        point = %{index: index, lat: lat, lng: wrap(x), at: at(seconds), region: region}
        {clock, [point | samples], rng}
      end)

    {Enum.reverse(samples), rng}
  end

  # What ingestion does with each point, in delivery order.
  defp decided_alerts(fixture, points) do
    {_, alerts} =
      Enum.reduce(points, {nil, []}, fn point, {state, alerts} = acc ->
        inside = Polygon.contains?(fixture.polygon, point.lat, point.lng)

        assert inside === expected_inside(point.region),
               "polygon.contains disagrees with the region a point was drawn from"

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
    |> window_by_2()
    |> Enum.flat_map(fn {before, after_} ->
      case {expected_inside(before.region), expected_inside(after_.region)} do
        {true, false} -> [{after_.index, :exited_safe_zone}]
        {false, true} -> [{after_.index, :entered_safe_zone}]
        {_, _} -> []
      end
    end)
  end

  # One trial: returns the totals with this trial's alerts, late points and
  # boundary points added.
  defp trial(fixtures, trial, {{alerts, stale, boundary}, rng}) do
    fixture = Enum.at(fixtures, rem(trial, length(fixtures)))
    {extra, rng} = below(rng, 21)
    {points, rng} = samples(rng, fixture, 30 + extra)
    decided = decided_alerts(fixture, points)

    assert decided === reference_alerts(points),
           "alerts differ from the reference model: " <> fixture.name

    late =
      points
      |> Enum.with_index()
      |> Enum.count(fn {point, index} ->
        points |> Enum.take(index) |> Enum.any?(fn earlier -> earlier.at > point.at end)
      end)

    on_edge = Enum.count(points, fn point -> point.region === :boundary end)
    {{alerts + length(decided), stale + late, boundary + on_edge}, rng}
  end

  test "polygon alerts match reference model property" do
    fixtures = fixtures()
    trials = 240

    {totals, _} =
      Enum.reduce(0..(trials - 1)//1, {{0, 0, 0}, 0x5EED_B3}, fn trial, acc ->
        trial(fixtures, trial, acc)
      end)

    # The generator must exercise every case it claims to.
    {alerts, stale, boundary} = totals
    assert alerts > 1000
    assert stale > 1000
    assert boundary > 1000
  end
end
