defmodule PetTracker.Domain.SafeZoneTest do
  @moduledoc """
  A port of the Gleam backend's `test/pet_tracker/domain/safe_zone_test.gleam`.
  Every Gleam test is ported. Gleam's `==` is `===` here, and a
  `json.UnableToDecode([DecodeError(..), ..])` pattern matches the first
  decode error, `{expected, found, path}`.
  """

  use ExUnit.Case, async: true

  alias PetTracker.Domain.{Decode, SafeZone, Time, Uuid}

  # `json.parse(text, decoder)`.
  defp parse(text, decoder), do: text |> Jason.decode!() |> decoder.()

  defp request(name, center_lat, center_lng, radius_m) do
    %{
      name: name,
      shape: nil,
      center_lat: center_lat,
      center_lng: center_lng,
      radius_m: radius_m,
      vertices: nil
    }
  end

  defp parse_request(body) do
    assert {:ok, request} = parse(body, &SafeZone.decode_request/1)
    SafeZone.validate(request)
  end

  # A closed 3-vertex ring around Buenos Aires, as JSON and as vertices.
  @triangle_json ~s([{"lat": -34.6, "lng": -58.38}, {"lat": -34.6, "lng": -58.37}, {"lat": -34.59, "lng": -58.37}, {"lat": -34.6, "lng": -58.38}])

  defp triangle do
    [
      %{lat: -34.6, lng: -58.38},
      %{lat: -34.6, lng: -58.37},
      %{lat: -34.59, lng: -58.37},
      %{lat: -34.6, lng: -58.38}
    ]
  end

  # Creation: circles -------------------------------------------------------------

  test "request decoder accepts integer numbers" do
    body =
      ~s({"name": "Home Yard", "center_lat": -34.6037, "center_lng": -58.3816, "radius_m": 150})

    assert parse(body, &SafeZone.decode_request/1) ===
             {:ok, request("Home Yard", -34.6037, -58.3816, 150.0)}
  end

  test "circle payload without shape is unchanged" do
    expected =
      {:ok, %{name: "Home Yard", geometry: {:circle, -34.6037, -58.3816, 150.0}}}

    assert parse_request(
             ~s({"name": "Home Yard", "center_lat": -34.6037, "center_lng": -58.3816, "radius_m": 150})
           ) === expected

    assert parse_request(
             ~s({"name": "Home Yard", "shape": "circle", "center_lat": -34.6037, "center_lng": -58.3816, "radius_m": 150})
           ) === expected
  end

  test "validate accepts valid zone" do
    assert SafeZone.validate(request(" Home Yard ", -34.6037, -58.3816, 150.0)) ===
             {:ok, %{name: "Home Yard", geometry: {:circle, -34.6037, -58.3816, 150.0}}}
  end

  test "validate rejects empty name" do
    assert SafeZone.validate(request("", 0.0, 0.0, 1.0)) === {:error, "name must not be empty"}
  end

  test "validate rejects out of range center" do
    assert {:error, "center_lat must be between -90.0 and 90.0"} =
             SafeZone.validate(request("Yard", 91.0, 0.0, 1.0))

    assert {:error, "center_lng must be between -180.0 and 180.0"} =
             SafeZone.validate(request("Yard", 0.0, -180.5, 1.0))
  end

  test "validate rejects bad radius" do
    assert SafeZone.validate(request("Yard", 0.0, 0.0, 0.0)) ===
             {:error, "radius_m must be greater than 0 and at most 100000"}

    assert {:error, _} = SafeZone.validate(request("Yard", 0.0, 0.0, -5.0))

    assert {:error, _} =
             SafeZone.validate(request("Yard", 0.0, 0.0, SafeZone.max_radius_m() + 1.0))

    assert {:ok, _} = SafeZone.validate(request("Yard", 0.0, 0.0, SafeZone.max_radius_m()))
  end

  test "circle requires its fields" do
    assert parse_request(~s({"name": "Yard", "center_lng": -58.3816, "radius_m": 150})) ===
             {:error, "Missing required field: center_lat"}

    assert parse_request(~s({"name": "Yard", "center_lat": -34.6, "center_lng": -58.3816})) ===
             {:error, "Missing required field: radius_m"}
  end

  test "circle rejects vertices" do
    assert parse_request(
             ~s({"name": "Yard", "shape": "circle", "center_lat": -34.6, "center_lng": -58.38, "radius_m": 150, "vertices": ) <>
               @triangle_json <> "}"
           ) === {:error, ~s(vertices requires shape "polygon")}

    # Without a shape the zone is a circle, so vertices are rejected too.
    assert parse_request(~s({"name": "Yard", "vertices": ) <> @triangle_json <> "}") ===
             {:error, ~s(vertices requires shape "polygon")}
  end

  test "validate rejects unknown shape" do
    assert parse_request(
             ~s({"name": "Yard", "shape": "hexagon", "vertices": ) <> @triangle_json <> "}"
           ) === {:error, ~s(shape must be "circle" or "polygon")}
  end

  # Creation: polygons ------------------------------------------------------------

  test "polygon request" do
    assert parse_request(
             ~s({"name": " Park ", "shape": "polygon", "vertices": ) <> @triangle_json <> "}"
           ) === {:ok, %{name: "Park", geometry: {:polygon, triangle()}}}
  end

  test "polygon rejects circle fields" do
    Enum.each(["center_lat", "center_lng", "radius_m"], fn field ->
      assert parse_request(
               ~s({"name": "Park", "shape": "polygon", "vertices": ) <>
                 @triangle_json <> ~s(, ") <> field <> ~s(": 10})
             ) === {:error, field <> ~s[ is not allowed with shape "polygon" (use vertices)]}
    end)
  end

  test "polygon requires valid vertices" do
    assert parse_request(~s({"name": "Park", "shape": "polygon"})) ===
             {:error, "Missing required field: vertices"}

    # Unclosed: the closing vertex is missing.
    assert parse_request(
             ~s({"name": "Park", "shape": "polygon", "vertices": [{"lat": 0, "lng": 0}, {"lat": 0, "lng": 1}, {"lat": 1, "lng": 1}, {"lat": 1, "lng": 0}]})
           ) ===
             {:error,
              "vertices must form a closed ring: the last vertex must repeat the first one"}

    assert {:error, {"Float", "String", ["vertices", "1", "lat"]}} =
             parse(
               ~s({"name": "Park", "shape": "polygon", "vertices": [{"lat": 0, "lng": 0}, {"lat": "x", "lng": 1}]}),
               &SafeZone.decode_request/1
             )
  end

  # JSON --------------------------------------------------------------------------

  defp stored_zone do
    assert {:ok, id} = Uuid.parse("11111111-2222-4333-8444-555555555555")
    assert {:ok, device_id} = Uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")

    %{
      id: id,
      device_id: device_id,
      name: "Home Yard",
      geometry: {:circle, -34.6037, -58.3816, 150.0},
      active: true,
      created_at: Time.from_unix_seconds(1_767_225_600)
    }
  end

  defp stored_polygon, do: %{stored_zone() | name: "Park", geometry: {:polygon, triangle()}}

  # `uuid.decoder()`.
  defp decode_uuid(value) do
    with {:ok, raw} <- Decode.string(value) do
      case Uuid.parse(raw) do
        {:ok, uuid} -> {:ok, uuid}
        :error -> {:error, {"Uuid", "String", []}}
      end
    end
  end

  # `decode.float`: only JSON numbers written as floats.
  defp decode_float(value) when is_float(value), do: {:ok, value}
  defp decode_float(value), do: {:error, {"Float", Decode.classify(value), []}}

  test "to_json round trip" do
    original = stored_zone()

    decoder = fn data ->
      with {:ok, id} <- Decode.field(data, "id", &decode_uuid/1),
           {:ok, device_id} <- Decode.field(data, "device_id", &decode_uuid/1),
           {:ok, name} <- Decode.field(data, "name", &Decode.string/1),
           {:ok, shape} <- Decode.field(data, "shape", &Decode.string/1),
           {:ok, center_lat} <- Decode.field(data, "center_lat", &decode_float/1),
           {:ok, center_lng} <- Decode.field(data, "center_lng", &decode_float/1),
           {:ok, radius_m} <- Decode.field(data, "radius_m", &decode_float/1),
           {:ok, active} <- Decode.field(data, "active", &Decode.bool/1),
           {:ok, created_at} <- Decode.field(data, "created_at", &Decode.string/1) do
        assert "circle" = shape
        assert {:ok, created_at} = Time.parse_rfc3339(created_at)

        {:ok,
         %{
           id: id,
           device_id: device_id,
           name: name,
           geometry: {:circle, center_lat, center_lng, radius_m},
           active: active,
           created_at: created_at
         }}
      end
    end

    encoded = Jason.encode!(SafeZone.to_json(original))
    assert parse(encoded, decoder) === {:ok, original}

    assert encoded ===
             ~s({"id":"11111111-2222-4333-8444-555555555555","device_id":"0f8fad5b-d9cb-469f-a165-70867728950e","name":"Home Yard","shape":"circle","center_lat":-34.6037,"center_lng":-58.3816,"radius_m":150.0,"active":true,"created_at":"2026-01-01T00:00:00Z"})
  end

  test "polygon to_json" do
    assert Jason.encode!(SafeZone.to_json(stored_polygon())) ===
             ~s({"id":"11111111-2222-4333-8444-555555555555","device_id":"0f8fad5b-d9cb-469f-a165-70867728950e","name":"Park","shape":"polygon","vertices":[{"lat":-34.6,"lng":-58.38},{"lat":-34.6,"lng":-58.37},{"lat":-34.59,"lng":-58.37},{"lat":-34.6,"lng":-58.38}],"active":true,"created_at":"2026-01-01T00:00:00Z"})
  end

  test "shape strings match migration 005" do
    assert SafeZone.shape_to_string(:circle) === "circle"
    assert SafeZone.shape_to_string(:polygon) === "polygon"
    assert SafeZone.shape_from_string("polygon") === {:ok, :polygon}
    assert SafeZone.shape_from_string("circle") === {:ok, :circle}
    assert SafeZone.shape_from_string("Polygon") === :error
  end

  # Partial updates ---------------------------------------------------------------

  defp parse_patch(body) do
    assert {:ok, request} = parse(body, &SafeZone.decode_patch/1)
    SafeZone.validate_patch(request)
  end

  defp no_change do
    %{
      name: nil,
      shape: nil,
      center_lat: nil,
      center_lng: nil,
      radius_m: nil,
      vertices: nil,
      active: nil
    }
  end

  test "patch toggle active" do
    assert parse_patch(~s({"active": false})) === {:ok, %{no_change() | active: false}}
  end

  test "patch accepts integer numbers and trims name" do
    assert parse_patch(
             ~s({"name": "  Park ", "center_lat": -34, "center_lng": -58, "radius_m": 200})
           ) ===
             {:ok,
              %{
                no_change()
                | name: "Park",
                  center_lat: -34.0,
                  center_lng: -58.0,
                  radius_m: 200.0
              }}
  end

  test "patch validates each field" do
    assert parse_patch(~s({"name": "  "})) === {:error, "name must not be empty"}

    assert parse_patch(~s({"center_lat": 91})) ===
             {:error, "center_lat must be between -90.0 and 90.0"}

    assert parse_patch(~s({"center_lng": -180.5})) ===
             {:error, "center_lng must be between -180.0 and 180.0"}

    assert parse_patch(~s({"radius_m": 0})) ===
             {:error, "radius_m must be greater than 0 and at most 100000"}

    assert parse_patch(~s({"radius_m": 100001})) ===
             {:error, "radius_m must be greater than 0 and at most 100000"}

    assert {:ok, _} = parse_patch(~s({"radius_m": 100000}))

    assert parse_patch(
             ~s({"vertices": [{"lat": 0, "lng": 0}, {"lat": 1, "lng": 1}, {"lat": 2, "lng": 2}, {"lat": 0, "lng": 0}]})
           ) ===
             {:error,
              "polygon must enclose a non-zero area: its vertices are collinear or nearly so"}

    assert parse_patch(~s({"shape": "square", "active": true})) ===
             {:error, ~s(shape must be "circle" or "polygon")}
  end

  test "patch accepts vertices" do
    assert parse_patch(~s({"vertices": ) <> @triangle_json <> "}") ===
             {:ok, %{no_change() | vertices: triangle()}}
  end

  test "patch rejects unknown and empty bodies" do
    assert parse_patch(~s({"radius": 10})) ===
             {:error,
              "Unknown field: radius (allowed: name, center_lat, center_lng, radius_m, vertices, active)"}

    assert parse_patch("{}") ===
             {:error,
              "Request body must include at least one of: name, center_lat, center_lng, radius_m, vertices, active"}

    # Read-only fields of the SafeZone JSON may be echoed back but are ignored.
    assert parse_patch(~s({"id": "x", "created_at": "y", "shape": "polygon"})) ===
             {:error,
              "Request body must include at least one of: name, center_lat, center_lng, radius_m, vertices, active"}

    Enum.each([stored_zone(), stored_polygon()], fn zone ->
      body = Jason.encode!(SafeZone.to_json(zone))
      assert {:ok, patch} = parse_patch(body)
      assert SafeZone.apply_patch(zone, patch) === {:ok, zone}
    end)
  end

  test "patch rejects mixed shapes" do
    assert parse_patch(~s({"vertices": ) <> @triangle_json <> ~s(, "radius_m": 10})) ===
             {:error, "vertices cannot be combined with center_lat, center_lng or radius_m"}

    assert parse_patch(~s({"shape": "polygon", "radius_m": 10})) ===
             {:error, ~s[radius_m is not allowed with shape "polygon" (use vertices)]}

    assert parse_patch(~s({"shape": "circle", "vertices": ) <> @triangle_json <> "}") ===
             {:error, ~s(vertices requires shape "polygon")}
  end

  test "patch decoder rejects wrong types" do
    assert {:error, {"Bool", "String", ["active"]}} =
             parse(~s({"active": "no"}), &SafeZone.decode_patch/1)

    assert {:error, {_expected, "Nil", ["name"]}} =
             parse(~s({"name": null}), &SafeZone.decode_patch/1)

    assert {:error, {"List", _found, ["vertices"]}} =
             parse(~s({"vertices": {}}), &SafeZone.decode_patch/1)
  end

  test "apply_patch merges" do
    zone = stored_zone()

    assert SafeZone.apply_patch(zone, %{no_change() | radius_m: 80.0}) ===
             {:ok, %{zone | geometry: {:circle, -34.6037, -58.3816, 80.0}}}

    assert SafeZone.apply_patch(zone, no_change()) === {:ok, zone}

    park = stored_polygon()

    moved = [
      %{lat: -34.5, lng: -58.38},
      %{lat: -34.5, lng: -58.37},
      %{lat: -34.49, lng: -58.37},
      %{lat: -34.5, lng: -58.38}
    ]

    assert SafeZone.apply_patch(park, %{no_change() | vertices: moved, active: false}) ===
             {:ok, %{park | geometry: {:polygon, moved}, active: false}}

    assert SafeZone.apply_patch(park, %{no_change() | name: "Dog park"}) ===
             {:ok, %{park | name: "Dog park"}}
  end

  test "apply_patch rejects the other shape" do
    assert SafeZone.apply_patch(stored_zone(), %{no_change() | vertices: triangle()}) ===
             {:error, "vertices can only be changed on a polygon safe zone"}

    Enum.each(
      [
        %{no_change() | radius_m: 80.0},
        %{no_change() | center_lat: -34.0},
        %{no_change() | center_lng: -58.0}
      ],
      fn patch ->
        assert SafeZone.apply_patch(stored_polygon(), patch) ===
                 {:error,
                  "center_lat, center_lng and radius_m can only be changed on a circle safe zone"}
      end
    )

    # Echoing the zone's own shape is allowed; changing it is not.
    assert SafeZone.apply_patch(stored_polygon(), %{no_change() | shape: :polygon, active: false}) ===
             {:ok, %{stored_polygon() | active: false}}

    assert SafeZone.apply_patch(stored_polygon(), %{no_change() | shape: :circle, active: false}) ===
             {:error, "shape cannot be changed: this safe zone is a polygon"}

    assert SafeZone.apply_patch(stored_zone(), %{no_change() | shape: :polygon, name: "x"}) ===
             {:error, "shape cannot be changed: this safe zone is a circle"}
  end

  test "resets_state only for geometry or activation changes" do
    zone = stored_zone()
    circle = fn lat, lng, radius -> %{zone | geometry: {:circle, lat, lng, radius}} end
    refute SafeZone.resets_state?(zone, zone)
    refute SafeZone.resets_state?(zone, %{zone | name: "Garden"})
    assert SafeZone.resets_state?(zone, %{zone | active: false})
    assert SafeZone.resets_state?(zone, circle.(-34.6037, -58.3816, 151.0))
    assert SafeZone.resets_state?(zone, circle.(-34.6, -58.3816, 150.0))
    assert SafeZone.resets_state?(zone, circle.(-34.6037, -58.38, 150.0))
  end

  test "resets_state for polygon changes" do
    park = stored_polygon()
    [first, second, third, _] = triangle()
    moved = [first, second, %{third | lat: -34.58}, first]
    refute SafeZone.resets_state?(park, park)
    refute SafeZone.resets_state?(park, %{park | name: "Dog park"})
    assert SafeZone.resets_state?(park, %{park | active: false})
    assert SafeZone.resets_state?(park, %{park | geometry: {:polygon, moved}})
  end
end
