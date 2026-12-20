defmodule PetTracker.Domain.AlertTest do
  @moduledoc "A port of the Gleam backend's `test/pet_tracker/domain/alert_test.gleam`."

  use ExUnit.Case, async: true

  alias PetTracker.Domain.{Alert, Time, Uuid}

  test "type string round trip" do
    assert Alert.type_to_string(:exited_safe_zone) == "exited_safe_zone"
    assert Alert.type_to_string(:entered_safe_zone) == "entered_safe_zone"
    assert Alert.type_from_string("exited_safe_zone") == {:ok, :exited_safe_zone}
    assert Alert.type_from_string("entered_safe_zone") == {:ok, :entered_safe_zone}
    assert Alert.type_from_string("battery") == :error
    assert Alert.type_from_string("LOW_BATTERY") == :error
  end

  test "battery type strings match migration 003" do
    assert Alert.type_to_string(:low_battery) == "low_battery"
    assert Alert.type_to_string(:critical_battery) == "critical_battery"

    Enum.each(
      [:exited_safe_zone, :entered_safe_zone, :low_battery, :critical_battery],
      fn alert_type ->
        assert Alert.type_from_string(Alert.type_to_string(alert_type)) == {:ok, alert_type}
      end
    )
  end

  test "message" do
    assert Alert.message(:exited_safe_zone, "Luna", "Home Yard", {:from_center, 312.46}) ==
             "Luna left safe zone 'Home Yard' (312.5 m from center)"

    assert Alert.message(:entered_safe_zone, "Luna", "Home Yard", {:from_center, 42.0}) ==
             "Luna entered safe zone 'Home Yard' (42.0 m from center)"
  end

  test "polygon message" do
    # Outside a polygon, distance_m is the distance to its nearest edge.
    assert Alert.message(:exited_safe_zone, "Luna", "Park", {:from_boundary, 137.04}) ==
             "Luna left safe zone 'Park' (137.0 m outside the boundary)"

    # Inside it is 0, so an entry reads without a distance.
    assert Alert.message(:entered_safe_zone, "Luna", "Park", {:from_boundary, 0.0}) ==
             "Luna entered safe zone 'Park' (inside the boundary)"
  end

  defp ids do
    assert {:ok, id} = Uuid.parse("11111111-2222-4333-8444-555555555555")
    assert {:ok, device_id} = Uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
    {id, device_id}
  end

  test "to_json with deleted zone" do
    {id, device_id} = ids()
    created = Time.from_unix_seconds(1_767_225_600)

    encoded =
      %{
        id: id,
        device_id: device_id,
        safe_zone_id: nil,
        alert_type: :exited_safe_zone,
        message: "Luna left safe zone 'Home Yard' (312.5 m from center)",
        latitude: -34.6,
        longitude: -58.38,
        recorded_at: created,
        created_at: created,
        acknowledged_at: nil
      }
      |> Alert.to_json()
      |> Jason.encode!()

    # The Gleam decoder: `decode.field` requires each key to be present
    # (`Map.fetch!`), `decode.optional(decode.string)` allows `null`.
    decoded = Jason.decode!(encoded)

    assert {Map.fetch!(decoded, "safe_zone_id"), Map.fetch!(decoded, "alert_type"),
            Map.fetch!(decoded, "recorded_at"), Map.fetch!(decoded, "acknowledged_at")} ==
             {nil, "exited_safe_zone", "2026-01-01T00:00:00Z", nil}

    # Not in the Gleam test: the exact encoding, pinning the key order of
    # `alert.to_json`.
    assert encoded ==
             ~s|{"id":"11111111-2222-4333-8444-555555555555","device_id":"0f8fad5b-d9cb-469f-a165-70867728950e","safe_zone_id":null,"alert_type":"exited_safe_zone","message":"Luna left safe zone 'Home Yard' (312.5 m from center)","latitude":-34.6,"longitude":-58.38,"recorded_at":"2026-01-01T00:00:00Z","created_at":"2026-01-01T00:00:00Z","acknowledged_at":null}|
  end

  test "to_json battery alert acknowledged" do
    {id, device_id} = ids()
    created = Time.from_unix_seconds(1_767_225_600)

    encoded =
      %{
        id: id,
        device_id: device_id,
        safe_zone_id: nil,
        alert_type: :critical_battery,
        message: "Luna battery is critical (9%)",
        latitude: -34.6,
        longitude: -58.38,
        recorded_at: created,
        created_at: created,
        acknowledged_at: Time.from_unix_seconds(1_767_225_660)
      }
      |> Alert.to_json()
      |> Jason.encode!()

    decoded = Jason.decode!(encoded)

    assert {Map.fetch!(decoded, "safe_zone_id"), Map.fetch!(decoded, "alert_type"),
            Map.fetch!(decoded, "acknowledged_at")} ==
             {nil, "critical_battery", "2026-01-01T00:01:00Z"}
  end
end
