defmodule PetTracker.Domain.CommunityTest do
  @moduledoc """
  A port of the Gleam backend's `test/pet_tracker/domain/community_test.gleam`.

  Gleam's `==` compiles to `=:=` and its `!=` to `/=`, so `==` assertions are
  ported as `===` and `!=` assertions as `!=`.

  Every Gleam test is ported. `to_json key order` and the tests under "Parity
  with the Gleam implementation" are extra: they pin the key order of
  `community.to_json` and outputs produced by the Gleam code.
  """

  use ExUnit.Case, async: true

  alias PetTracker.Domain.{Community, Decode, Time, Uuid}

  @secret "test-secret-key-base-0123456789abcdef0123456789"

  defp id(raw) do
    {:ok, id} = Uuid.parse(raw)
    id
  end

  defp owner_a, do: id("0f8fad5b-d9cb-469f-a165-70867728950e")

  defp owner_b, do: id("7c9e6679-7425-40de-944b-e07fc1f90ae7")

  defp device_a, do: id("16fd2706-8baf-433b-82eb-8c7fada847da")

  # 2026-01-01T00:00:00Z plus `seconds`.
  defp at(seconds), do: Time.from_unix_seconds(1_767_225_600 + seconds)

  defp fix(latitude, longitude, seconds),
    do: %{latitude: latitude, longitude: longitude, recorded_at: at(seconds)}

  # The projection of an owner's device with the given settings at `at(0)`.
  defp project(opts) do
    Community.project_for_storage(
      secret_key_base: @secret,
      owner_id: Keyword.fetch!(opts, :owner_id),
      map_visibility: Keyword.fetch!(opts, :map_visibility),
      approximate_location: Keyword.fetch!(opts, :approximate_location),
      is_lost: Keyword.fetch!(opts, :is_lost),
      lost_expires_at: Keyword.fetch!(opts, :lost_expires_at),
      now: at(0),
      last_location: Keyword.fetch!(opts, :last_location)
    )
  end

  # A `community`, approximate, not lost projection of `owner_id`'s fix.
  defp approximate(owner_id, latitude, longitude, seconds) do
    %{} =
      projection =
      project(
        owner_id: owner_id,
        map_visibility: :community,
        approximate_location: true,
        is_lost: false,
        lost_expires_at: nil,
        last_location: fix(latitude, longitude, seconds)
      )

    projection
  end

  # A lost report that is still in force at `at(0)`.
  defp lost_until, do: at(86_400)

  # Visibility ----------------------------------------------------------------------

  test "visibility rule" do
    assert Community.visible_on_community_map?(:community, false) == true
    assert Community.visible_on_community_map?(:community, true) == true
    assert Community.visible_on_community_map?(:lost_only, true) == true
    assert Community.visible_on_community_map?(:lost_only, false) == false
    assert Community.visible_on_community_map?(:private, false) == false
    assert Community.visible_on_community_map?(:private, true) == false
  end

  test "lost reports expire" do
    assert Community.effectively_lost?(true, at(1), at(0)) == true
    assert Community.effectively_lost?(true, at(0), at(0)) == false
    assert Community.effectively_lost?(true, at(-1), at(0)) == false
    assert Community.effectively_lost?(true, nil, at(0)) == false
    assert Community.effectively_lost?(false, at(1), at(0)) == false
  end

  test "hidden pets have no projection" do
    location = fix(-34.6037, -58.3816, 30)
    # No fix yet.
    assert project(
             owner_id: owner_a(),
             map_visibility: :community,
             approximate_location: true,
             is_lost: true,
             lost_expires_at: lost_until(),
             last_location: nil
           ) === nil

    # Private, even while lost.
    assert project(
             owner_id: owner_a(),
             map_visibility: :private,
             approximate_location: false,
             is_lost: true,
             lost_expires_at: lost_until(),
             last_location: location
           ) === nil

    # Lost only, not lost.
    assert project(
             owner_id: owner_a(),
             map_visibility: :lost_only,
             approximate_location: true,
             is_lost: false,
             lost_expires_at: nil,
             last_location: location
           ) === nil

    # Lost only, with an expired report.
    assert project(
             owner_id: owner_a(),
             map_visibility: :lost_only,
             approximate_location: true,
             is_lost: true,
             lost_expires_at: at(0),
             last_location: location
           ) === nil
  end

  test "lost pets are exact" do
    for map_visibility <- [:community, :lost_only] do
      assert project(
               owner_id: owner_a(),
               map_visibility: map_visibility,
               approximate_location: true,
               is_lost: true,
               lost_expires_at: lost_until(),
               last_location: fix(-34.6037, -58.3816, 30)
             ) === %{
               latitude: -34.6037,
               longitude: -58.3816,
               recorded_at: at(30),
               is_lost: true,
               is_approximate: false,
               approximate_radius_m: nil
             }
    end
  end

  test "community pets are approximate" do
    projection = approximate(owner_a(), -34.6037, -58.3816, 30)
    assert projection.is_lost == false
    assert projection.is_approximate == true
    assert projection.approximate_radius_m === 150
    assert projection.recorded_at === at(30)
    assert {projection.latitude, projection.longitude} != {-34.6037, -58.3816}

    assert Community.distance_m(
             {-34.6037, -58.3816},
             {projection.latitude, projection.longitude}
           ) <=
             150.0
  end

  test "owners can opt out of approximation" do
    assert project(
             owner_id: owner_a(),
             map_visibility: :community,
             approximate_location: false,
             is_lost: false,
             lost_expires_at: nil,
             last_location: fix(-34.6037, -58.3816, 30)
           ) === %{
             latitude: -34.6037,
             longitude: -58.3816,
             recorded_at: at(30),
             is_lost: false,
             is_approximate: false,
             approximate_radius_m: nil
           }
  end

  # T5: `tracking_mode` is not an input of the projection at all; only the
  # explicit, unexpired lost report makes a pet exact or reveals a
  # `lost_only` pet.
  test "live tracking is decoupled from lost" do
    location = fix(-34.6037, -58.3816, 30)
    # A Live-cadence pet that is not reported lost stays approximate...
    %{} =
      not_lost =
      project(
        owner_id: owner_a(),
        map_visibility: :community,
        approximate_location: true,
        is_lost: false,
        lost_expires_at: nil,
        last_location: location
      )

    assert not_lost.is_approximate and not not_lost.is_lost
    # ...and hidden when lost_only.
    assert project(
             owner_id: owner_a(),
             map_visibility: :lost_only,
             approximate_location: true,
             is_lost: false,
             lost_expires_at: nil,
             last_location: location
           ) === nil

    # Reported lost: exact for community and lost_only, hidden when private.
    for map_visibility <- [:community, :lost_only] do
      %{} =
        lost =
        project(
          owner_id: owner_a(),
          map_visibility: map_visibility,
          approximate_location: true,
          is_lost: true,
          lost_expires_at: lost_until(),
          last_location: location
        )

      assert lost.is_lost and not lost.is_approximate
      assert {lost.latitude, lost.longitude} === {-34.6037, -58.3816}
    end

    # An expired report counts as not lost: approximate again.
    %{} =
      expired =
      project(
        owner_id: owner_a(),
        map_visibility: :community,
        approximate_location: true,
        is_lost: true,
        lost_expires_at: at(-1),
        last_location: location
      )

    assert expired === not_lost
  end

  # Static owner-keyed anchors -----------------------------------------------------------

  # The south-west corner and size in degrees of the 150 m cell containing a
  # fix, as `{min_lat, min_lng, cell_lat, cell_lng}`.
  defp cell_bounds(latitude, longitude) do
    cell_lat = 150.0 / 111_320.0
    {row, column} = Community.cell(latitude, longitude)
    center_lat = (row + 0.5) * cell_lat
    cell_lng = 150.0 / (111_320.0 * float_max(:math.cos(center_lat * :math.pi() / 180.0), 0.1))
    {row * cell_lat, column * cell_lng, cell_lat, cell_lng}
  end

  # A deterministic pseudo-random fraction in [0.02, 0.98).
  defp fraction(seed) do
    value = rem(seed * 7919 + 104_729, 9973)
    0.02 + 0.96 * value / 9973.0
  end

  # T2: any number of fixes anywhere inside one cell, at any time, publish
  # exactly one point, so averaging reports converges to the anchor, never to
  # the real position.
  test "averaging converges to one anchor" do
    {min_lat, min_lng, cell_lat, cell_lng} = cell_bounds(-34.6037, -58.3816)

    points =
      0..149
      |> Enum.map(fn i ->
        latitude = min_lat + fraction(i) * cell_lat
        longitude = min_lng + fraction(i * 31 + 7) * cell_lng
        assert Community.cell(latitude, longitude) === Community.cell(-34.6037, -58.3816)
        # Uploads spread over about a month, every 4h 57m.
        projection = approximate(owner_a(), latitude, longitude, i * 17_820 + i)
        {projection.latitude, projection.longitude}
      end)
      |> Enum.uniq()

    assert points === [Community.fuzz(@secret, owner_a(), -34.6037, -58.3816)]
  end

  # T4: anchors are keyed by owner, never by device: two pets of one
  # household in one cell share one point, and other owners get other points.
  test "anchors are keyed by owner" do
    {min_lat, min_lng, cell_lat, cell_lng} = cell_bounds(-34.6037, -58.3816)
    first = approximate(owner_a(), min_lat + 0.2 * cell_lat, min_lng + 0.3 * cell_lng, 0)
    second = approximate(owner_a(), min_lat + 0.8 * cell_lat, min_lng + 0.9 * cell_lng, 600)
    assert {first.latitude, first.longitude} === {second.latitude, second.longitude}
    other = approximate(owner_b(), min_lat + 0.2 * cell_lat, min_lng + 0.3 * cell_lng, 0)
    assert {first.latitude, first.longitude} != {other.latitude, other.longitude}
    # The anchor takes no device id at all, and a different secret moves it.
    assert Community.fuzz(@secret, owner_a(), -34.6037, -58.3816) !=
             Community.fuzz(
               "another-secret-key-base-0123456789abcdef",
               owner_a(),
               -34.6037,
               -58.3816
             )
  end

  test "anchors differ between cells" do
    # Neighbouring cells of one owner get unrelated offsets.
    points =
      0..49
      |> Enum.map(fn step ->
        projection = approximate(owner_a(), -34.6037 + step * 0.0014, -58.3816, 0)
        {row, _} = Community.cell(projection.latitude, projection.longitude)
        center = (row + 0.5) * (150.0 / 111_320.0)
        projection.latitude - center
      end)
      |> Enum.uniq()

    assert length(points) > 45
  end

  # Fixes all over the globe, including both poles and the antimeridian.
  defp sample_fixes do
    latitudes =
      Enum.map(0..34, fn i -> -84.7 + i * 4.97 end) ++
        [-89.99, -89.9, -0.0001, 0.0, 0.0001, 89.9, 89.99]

    longitudes =
      Enum.map(0..15, fn i -> -179.37 + i * 23.91 end) ++
        [-180.0, -179.9999, 179.9999, 180.0, 0.0]

    for lat <- latitudes, lng <- longitudes, do: {lat, lng}
  end

  test "anchors stay within 150 m" do
    fixes = sample_fixes()
    assert length(fixes) > 800

    for {latitude, longitude} = fix <- fixes, owner_id <- [owner_a(), owner_b()] do
      projection = approximate(owner_id, latitude, longitude, 0)
      distance = Community.distance_m(fix, {projection.latitude, projection.longitude})
      assert distance <= 150.0, inspect({fix, distance})
      assert projection.latitude >= -90.0 and projection.latitude <= 90.0
      assert projection.longitude >= -180.0 and projection.longitude <= 180.0
    end
  end

  # Change detection ----------------------------------------------------------------

  # T7: a non-lost pet that stays in its cell publishes nothing; crossing a
  # cell, being lost, appearing and disappearing all publish.
  test "change detection" do
    {min_lat, min_lng, cell_lat, cell_lng} = cell_bounds(-34.6037, -58.3816)

    inside = fn i ->
      approximate(
        owner_a(),
        min_lat + fraction(i) * cell_lat,
        min_lng + fraction(i + 11) * cell_lng,
        i * 300
      )
    end

    first = inside.(0)
    # Repeated same-cell fixes, minutes to hours apart: no change.
    for i <- 1..30 do
      next = inside.(i)
      assert next.recorded_at != first.recorded_at
      assert Community.has_published_change?(first, next) == false
      assert Community.needs_update?(first, next) == false
    end

    # Crossing into the next cell north.
    crossed = approximate(owner_a(), min_lat + 1.5 * cell_lat, min_lng, 9000)
    assert Community.has_published_change?(first, crossed) == true
    # Lost: every advancing fix, even at the same spot.
    lost = %{
      latitude: -34.6037,
      longitude: -58.3816,
      recorded_at: at(30),
      is_lost: true,
      is_approximate: false,
      approximate_radius_m: nil
    }

    later = %{lost | recorded_at: at(60)}
    assert Community.has_published_change?(lost, later) == true
    assert Community.needs_update?(lost, later) == true
    # ...but re-deriving the same lost projection stores nothing.
    assert Community.needs_update?(lost, lost) == false
    # Found, approximate again in the same place: a change.
    assert Community.has_published_change?(lost, first) == true
    # Exact (approximate_location off) pets publish when the fix moves.
    exact = %{lost | is_lost: false, recorded_at: at(90)}
    moved = %{exact | latitude: -34.6038}
    assert Community.has_published_change?(exact, moved) == true
    assert Community.has_published_change?(exact, %{exact | recorded_at: at(120)}) == false
    # Appearing, disappearing, and staying hidden.
    assert Community.has_published_change?(nil, first) == true
    assert Community.has_published_change?(first, nil) == true
    assert Community.has_published_change?(nil, nil) == false
    assert Community.needs_update?(nil, nil) == false
  end

  # Spatial helpers -------------------------------------------------------------------

  test "distance" do
    # One degree of latitude on the PostGIS sphere.
    degree = Community.distance_m({0.0, 0.0}, {1.0, 0.0})
    assert abs(degree - 111_195.08) < 0.1
    assert Community.distance_m({10.0, 179.9999}, {10.0, -179.9999}) < 25.0
  end

  test "cell" do
    {row, column} = Community.cell(-34.6037, -58.3816)
    assert row === -25_681
    assert column < 0
    # About 150 m north is the next row.
    assert elem(Community.cell(-34.6037 + 150.0 / 111_320.0, -58.3816), 0) === row + 1
  end

  # JSON ----------------------------------------------------------------------------

  defp pet(owner_handle) do
    %{
      pet_id: device_a(),
      name: "Luna",
      owner_handle: owner_handle,
      status: Community.status(false),
      is_lost: false,
      latitude: -34.6,
      longitude: -58.38,
      is_approximate: true,
      approximate_radius_m: 150,
      recorded_at: at(0)
    }
  end

  # `json.parse(encoded, decode.at([key], decoder))`.
  defp parse_at(encoded, key, decoder),
    do: encoded |> Jason.decode!() |> Decode.field(key, decoder)

  test "to_json has only public fields" do
    encoded = Jason.encode!(Community.to_json(pet("Ana")))
    assert %{} = fields = Jason.decode!(encoded)

    assert fields |> Map.keys() |> Enum.sort() === [
             "approximate_radius_m",
             "is_approximate",
             "is_lost",
             "latitude",
             "longitude",
             "name",
             "owner_handle",
             "pet_id",
             "recorded_at",
             "status"
           ]

    assert parse_at(encoded, "approximate_radius_m", &Decode.int/1) === {:ok, 150}
    assert parse_at(encoded, "owner_handle", &Decode.string/1) === {:ok, "Ana"}
    assert parse_at(encoded, "status", &Decode.string/1) === {:ok, "community"}

    exact = %{
      pet(nil)
      | status: Community.status(true),
        is_lost: true,
        is_approximate: false,
        approximate_radius_m: nil
    }

    encoded = Jason.encode!(Community.to_json(exact))

    assert parse_at(encoded, "approximate_radius_m", Decode.optional(&Decode.int/1)) ===
             {:ok, nil}

    assert parse_at(encoded, "owner_handle", Decode.optional(&Decode.string/1)) === {:ok, nil}
    assert parse_at(encoded, "status", &Decode.string/1) === {:ok, "lost"}
    refute String.contains?(encoded, "display_name")
  end

  # Not in the Gleam suite, whose decoders ignore key order: the key order of
  # `community.to_json`.
  test "to_json key order" do
    assert Jason.encode!(Community.to_json(pet("Ana"))) ===
             ~s({"pet_id":"16fd2706-8baf-433b-82eb-8c7fada847da","name":"Luna",) <>
               ~s("owner_handle":"Ana","status":"community","is_lost":false,"latitude":-34.6,) <>
               ~s("longitude":-58.38,"is_approximate":true,"approximate_radius_m":150,) <>
               ~s("recorded_at":"2026-01-01T00:00:00Z"})
  end

  # Parity with the Gleam implementation ----------------------------------------------
  #
  # Not in the Gleam suite. The expected values were produced by running the
  # Gleam `community.fuzz`, `community.cell` and `community.project_for_storage`
  # (gleam v1.15.2, OTP 28, commit b270591) on the same inputs.

  test "fuzz and cell match the Gleam implementation" do
    another = "another-secret-key-base-0123456789abcdef"

    cases = [
      {@secret, owner_a(), -34.6037, -58.3816, {-34.603962, -58.381811}, {-25_681, -35_663}},
      {@secret, owner_b(), -34.6037, -58.3816, {-34.603584, -58.382071}, {-25_681, -35_663}},
      {another, owner_a(), -34.6037, -58.3816, {-34.603721, -58.382151}, {-25_681, -35_663}},
      {@secret, owner_a(), 0.0, 0.0, {4.95e-4, 5.28e-4}, {0, 0}},
      {@secret, owner_a(), -0.0, -0.0, {4.95e-4, 5.28e-4}, {0, 0}},
      {@secret, owner_a(), 89.99, 179.9999, {89.990002, -179.997119}, {66_784, 13_358}},
      {@secret, owner_b(), -89.99, -180.0, {-89.98991, -179.999724}, {-66_785, -13_359}},
      {@secret, owner_a(), 51.5007, -0.1246, {51.501113, -0.124271}, {38_220, -58}},
      {@secret, owner_b(), 10.0, 179.9999, {10.000192, -179.999924}, {7421, 131_554}}
    ]

    for {secret, owner_id, latitude, longitude, anchor, cell} <- cases do
      assert Community.fuzz(secret, owner_id, latitude, longitude) === anchor
      assert Community.cell(latitude, longitude) === cell
    end

    # SHA-256 over `<<lat:float, lng:float, row:64, column:64>>` of the anchor
    # and cell of every sample fix, for both owners, in Gleam.
    bytes =
      for {latitude, longitude} <- sample_fixes(),
          owner_id <- [owner_a(), owner_b()],
          into: <<>> do
        {fuzzed_lat, fuzzed_lng} = Community.fuzz(@secret, owner_id, latitude, longitude)
        {row, column} = Community.cell(latitude, longitude)
        <<fuzzed_lat::float, fuzzed_lng::float, row::64, column::64>>
      end

    assert length(sample_fixes()) == 882

    assert Base.encode16(:crypto.hash(:sha256, bytes), case: :lower) ==
             "f7dc4b56cbc5b05076734fd852e3c7fd7f9d8aa27ef6ed8c4dd4505b7e8f7404"
  end

  test "approximate projection matches the Gleam implementation" do
    assert approximate(owner_a(), -34.6037, -58.3816, 30) === %{
             latitude: -34.603962,
             longitude: -58.381811,
             recorded_at: at(30),
             is_lost: false,
             is_approximate: true,
             approximate_radius_m: 150
           }
  end

  test "signed zero is not a published change, as in Gleam" do
    # Gleam's `!=` compiles to Erlang's `/=`, so `0.0` and `-0.0` compare equal.
    exact = %{
      latitude: 0.0,
      longitude: 10.0,
      recorded_at: at(0),
      is_lost: false,
      is_approximate: false,
      approximate_radius_m: nil
    }

    negative = %{exact | latitude: -0.0}
    assert Community.has_published_change?(exact, negative) == false
    assert Community.needs_update?(exact, negative) == false
  end

  # Helpers ---------------------------------------------------------------------------

  # `gleam/float.max`.
  defp float_max(a, b), do: if(a > b, do: a, else: b)
end
