defmodule InternetOfDogs.Domain.AdminTest do
  @moduledoc """
  The pure parts of the platform admin API: the operational status rule,
  the listing query parameters, the role patch, and the JSON (which must
  never carry a secret).
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.{Admin, DeviceConfig, Time}

  @device_id "0f8fad5b-d9cb-469f-a165-70867728950e"
  @owner_id "7c9e6679-7425-40de-944b-e07fc1f90ae7"
  @other_id "a0000000-0000-4000-8000-00000000000a"
  @epoch 1_767_225_600

  @secrets [
    "password_hash",
    "token_hash",
    "secret",
    "auth",
    "p256dh",
    "device_token",
    "session_token",
    "$pbkdf2",
    "whsec_",
    "pts_",
    "ptk_"
  ]

  defp at(seconds), do: Time.from_unix_seconds(@epoch + seconds)

  defp config(overrides \\ []), do: struct!(DeviceConfig.default(@device_id), overrides)

  # The status of a fix `age_s` seconds old.
  defp status(age_s, config), do: Admin.operational_status(at(0), config, at(age_s))

  # Operational status ---------------------------------------------------------

  test "a collar without a fix was never seen" do
    for mode <- [:normal, :live, :eco] do
      assert Admin.operational_status(nil, config(tracking_mode: mode), at(0)) == :never_seen
    end
  end

  test "normal mode allows for the stationary backoff" do
    # Defaults: normal 300 s, stationary_max 1800 s, so the collar may sleep
    # 1800 s between wakes: online up to 3600 s, stale up to 10800 s.
    defaults = config()
    assert Admin.effective_interval_s(defaults) == 1800

    assert status(0, defaults) == :online
    assert status(3600, defaults) == :online
    assert status(3601, defaults) == :stale
    assert status(10_800, defaults) == :stale
    assert status(10_801, defaults) == :offline

    # The longest backoff the bounds allow: stationary_max 7200 s.
    slow = config(normal_interval_s: 3600, eco_interval_s: 7200, stationary_max_interval_s: 7200)
    assert Admin.effective_interval_s(slow) == 7200
    assert status(14_400, slow) == :online
    assert status(14_401, slow) == :stale
    assert status(43_200, slow) == :stale
    assert status(43_201, slow) == :offline
  end

  test "the floors apply to fast cadences" do
    # normal 60 s and stationary_max 60 s: 2x and 6x stay under the floors.
    fast =
      config(
        live_interval_s: 15,
        normal_interval_s: 60,
        stationary_max_interval_s: 60
      )

    assert Admin.effective_interval_s(fast) == 60
    assert status(600, fast) == :online
    assert status(601, fast) == :stale
    assert status(3600, fast) == :stale
    assert status(3601, fast) == :offline
  end

  test "live mode uses the live interval" do
    live = config(tracking_mode: :live)
    assert Admin.effective_interval_s(live) == 30
    # 2 x 30 and 6 x 30 are below the 600 s and 3600 s floors.
    assert status(600, live) == :online
    assert status(601, live) == :stale
    assert status(3600, live) == :stale
    assert status(3601, live) == :offline

    # The slowest live cadence (300 s): online up to 600 s, stale up to 3600 s.
    slowest = config(tracking_mode: :live, live_interval_s: 300)
    assert status(600, slowest) == :online
    assert status(601, slowest) == :stale
    assert status(3601, slowest) == :offline
  end

  test "eco mode uses the eco interval" do
    eco = config(tracking_mode: :eco)
    assert Admin.effective_interval_s(eco) == 900
    assert status(1800, eco) == :online
    assert status(1801, eco) == :stale
    assert status(5400, eco) == :stale
    assert status(5401, eco) == :offline

    slowest = config(tracking_mode: :eco, eco_interval_s: 7200)
    assert status(14_400, slowest) == :online
    assert status(14_401, slowest) == :stale
    assert status(43_200, slowest) == :stale
    assert status(43_201, slowest) == :offline
  end

  test "ages are whole seconds and future fixes count as fresh" do
    live = config(tracking_mode: :live)
    half = div(1_000_000_000, 2)

    # 600.9 s apart, but 600 whole seconds: online.
    assert Admin.operational_status(at(0), live, at(600) + 900_000_000) == :online
    # 600.7 s apart, but floor(now) - floor(recorded_at) is 601 whole
    # seconds (as in SQL): stale.
    assert Admin.operational_status(at(0) + 800_000_000, live, at(601) + half) == :stale

    # A collar clock ahead of the server.
    assert Admin.operational_status(at(120), live, at(0)) == :online
  end

  test "the thresholds the SQL rule is built from" do
    assert Admin.status_thresholds() == %{
             online_factor: 2,
             online_floor_s: 600,
             stale_factor: 6,
             stale_floor_s: 3600
           }

    sql = InternetOfDogs.DB.Admin.status_sql()

    for fragment <- [
          "WHEN d.last_recorded_at IS NULL THEN 'never_seen'",
          "WHEN 'live' THEN d.live_interval_s",
          "WHEN 'eco' THEN d.eco_interval_s",
          "ELSE GREATEST(d.normal_interval_s, d.stationary_max_interval_s)",
          "floor(extract(epoch FROM $1::timestamptz))::bigint",
          "floor(extract(epoch FROM d.last_recorded_at))::bigint",
          ", 600) THEN 'online'",
          ", 3600) THEN 'stale'",
          "ELSE 'offline' END"
        ] do
      assert sql =~ fragment, fragment
    end
  end

  test "statuses round-trip through their strings" do
    assert Admin.statuses() == [:online, :stale, :offline, :never_seen]

    for status <- Admin.statuses() do
      assert Admin.status_from_string(Admin.status_to_string(status)) == {:ok, status}
    end

    assert Admin.status_from_string("ONLINE") ==
             {:error, "status must be one of: online, stale, offline, never_seen"}
  end

  test "audit actions round-trip through their strings" do
    assert Admin.audit_actions() == [
             :owner_role_changed,
             :owner_sessions_revoked,
             :device_lost_cleared,
             :delivery_retried,
             :community_report_removed
           ]

    for action <- Admin.audit_actions() do
      assert Admin.action_from_string(Admin.action_to_string(action)) == {:ok, action}
    end

    assert {:error, "action must be one of: " <> _} = Admin.action_from_string("deleted")

    for target <- [:owner, :device, :delivery, :community_report] do
      assert Admin.target_type_from_string(Admin.target_type_to_string(target)) == {:ok, target}
    end

    assert Admin.target_type_from_string("alert") == :error
  end

  # Query parameters -----------------------------------------------------------

  test "owners query defaults" do
    assert Admin.parse_owners_query([]) == {:ok, %{q: nil, role: nil, limit: 50, offset: 0}}
  end

  test "owners query parses every filter" do
    assert Admin.parse_owners_query([
             {"q", "  Ana  "},
             {"role", "admin"},
             {"limit", "200"},
             {"offset", "40"},
             {"unknown", "ignored"}
           ]) == {:ok, %{q: "Ana", role: :admin, limit: 200, offset: 40}}

    assert {:ok, %{role: :owner}} = Admin.parse_owners_query([{"role", "owner"}])
    # The first of a repeated key wins.
    assert {:ok, %{limit: 1}} = Admin.parse_owners_query([{"limit", "1"}, {"limit", "nope"}])
  end

  test "owners query rejects invalid filters" do
    assert Admin.parse_owners_query([{"role", "root"}]) ==
             {:error, "role must be one of: owner, admin"}

    for limit <- ["0", "201", "-1", "ten", "", "1.5"] do
      assert Admin.parse_owners_query([{"limit", limit}]) ==
               {:error, "limit must be an integer between 1 and 200"},
             limit
    end

    for offset <- ["-1", "1000001", "x", ""] do
      assert Admin.parse_owners_query([{"offset", offset}]) ==
               {:error, "offset must be an integer between 0 and 1000000"},
             offset
    end

    assert {:ok, %{offset: 1_000_000}} = Admin.parse_owners_query([{"offset", "1000000"}])
  end

  test "search text is trimmed, bounded and must be text" do
    # Blank means no search.
    for q <- ["", "   ", "\t"] do
      assert {:ok, %{q: nil}} = Admin.parse_owners_query([{"q", q}])
      assert {:ok, %{q: nil}} = Admin.parse_devices_query([{"q", q}])
    end

    # 100 code points (multi-byte included) is the most.
    hundred = String.duplicate("ñ", 100)
    assert {:ok, %{q: ^hundred}} = Admin.parse_devices_query([{"q", " " <> hundred <> " "}])

    assert Admin.parse_devices_query([{"q", hundred <> "x"}]) ==
             {:error, "q must be at most 100 characters long"}

    # Pattern characters are plain text (the database layer escapes them).
    assert {:ok, %{q: "50%_\\"}} = Admin.parse_owners_query([{"q", "50%_\\"}])

    for bad <- [<<0xFF, 0xFE>>, "a" <> <<0>> <> "b"] do
      assert Admin.parse_owners_query([{"q", bad}]) == {:error, "q must be valid UTF-8 text"}
      assert Admin.parse_devices_query([{"q", bad}]) == {:error, "q must be valid UTF-8 text"}
    end
  end

  test "devices query defaults" do
    assert Admin.parse_devices_query([]) ==
             {:ok,
              %{
                q: nil,
                owner_id: nil,
                status: nil,
                battery_tier: nil,
                lost_only: false,
                limit: 50,
                offset: 0
              }}
  end

  test "devices query parses every filter" do
    assert Admin.parse_devices_query([
             {"q", "luna"},
             {"owner_id", String.upcase(@owner_id)},
             {"status", "never_seen"},
             {"battery_tier", "critical"},
             {"lost_only", "true"},
             {"limit", "10"},
             {"offset", "5"}
           ]) ==
             {:ok,
              %{
                q: "luna",
                owner_id: @owner_id,
                status: :never_seen,
                battery_tier: :critical,
                lost_only: true,
                limit: 10,
                offset: 5
              }}

    for status <- ["online", "stale", "offline", "never_seen"] do
      assert {:ok, %{status: parsed}} = Admin.parse_devices_query([{"status", status}])
      assert Admin.status_to_string(parsed) == status
    end

    assert {:ok, %{lost_only: false}} = Admin.parse_devices_query([{"lost_only", "false"}])
  end

  test "devices query rejects invalid filters" do
    for {params, message} <- [
          {[{"owner_id", "not-a-uuid"}], "owner_id must be a valid UUID"},
          {[{"owner_id", ""}], "owner_id must be a valid UUID"},
          {[{"status", "lost"}], "status must be one of: online, stale, offline, never_seen"},
          {[{"battery_tier", "empty"}], "battery_tier must be one of: normal, low, critical"},
          {[{"lost_only", "1"}], "lost_only must be true or false"},
          {[{"lost_only", "TRUE"}], "lost_only must be true or false"},
          {[{"limit", "0"}], "limit must be an integer between 1 and 200"},
          {[{"offset", "-5"}], "offset must be an integer between 0 and 1000000"}
        ] do
      assert Admin.parse_devices_query(params) == {:error, message}, inspect(params)
    end
  end

  test "deliveries query" do
    assert Admin.parse_deliveries_query([]) ==
             {:ok, %{status: nil, channel: nil, limit: 50, offset: 0}}

    assert Admin.parse_deliveries_query([
             {"status", "dead_letter"},
             {"channel", "webhook"},
             {"limit", "3"},
             {"offset", "6"}
           ]) == {:ok, %{status: :dead_letter, channel: :webhook, limit: 3, offset: 6}}

    assert {:ok, %{status: :pending, channel: :web_push}} =
             Admin.parse_deliveries_query([{"status", "pending"}, {"channel", "web_push"}])

    assert Admin.parse_deliveries_query([{"status", "failed"}]) ==
             {:error, "status must be one of: pending, delivered, dead_letter"}

    assert Admin.parse_deliveries_query([{"channel", "email"}]) ==
             {:error, "channel must be one of: web_push, webhook, mobile_push"}

    assert Admin.parse_deliveries_query([{"limit", "500"}]) ==
             {:error, "limit must be an integer between 1 and 200"}
  end

  test "community reports query" do
    parse = &Admin.parse_community_reports_query/1
    assert parse.([]) == {:ok, %{status: nil, flagged_only: false, limit: 50, offset: 0}}

    for status <- [:active, :reunited, :expired, :removed] do
      params = [{"status", Atom.to_string(status)}, {"flagged_only", "true"}, {"limit", "5"}]
      assert parse.(params) == {:ok, %{status: status, flagged_only: true, limit: 5, offset: 0}}
    end

    assert parse.([{"status", "flagged"}]) ==
             {:error, "status must be one of: active, reunited, expired, removed"}

    assert parse.([{"flagged_only", "1"}]) == {:error, "flagged_only must be true or false"}
  end

  test "audit query" do
    assert Admin.parse_audit_query([]) == {:ok, %{action: nil, limit: 50, offset: 0}}

    for action <- Admin.audit_actions() do
      assert Admin.parse_audit_query([{"action", Admin.action_to_string(action)}]) ==
               {:ok, %{action: action, limit: 50, offset: 0}}
    end

    assert {:error, "action must be one of: " <> _} =
             Admin.parse_audit_query([{"action", "owner_deleted"}])

    assert Admin.parse_audit_query([{"offset", "nope"}]) ==
             {:error, "offset must be an integer between 0 and 1000000"}
  end

  test "cells query" do
    assert Admin.parse_cells_query([]) ==
             {:ok, %{q: nil, rat: nil, device_id: nil, limit: 50, offset: 0}}

    for rat <- ["lte_cat_m", "nb_iot", "lte", "gsm"] do
      assert Admin.parse_cells_query([
               {"q", "  999-901 "},
               {"rat", rat},
               {"device_id", String.upcase(@device_id)},
               {"limit", "200"},
               {"offset", "1000000"}
             ]) ==
               {:ok,
                %{q: "999-901", rat: rat, device_id: @device_id, limit: 200, offset: 1_000_000}}
    end

    assert {:ok, %{q: nil}} = Admin.parse_cells_query([{"q", "  "}])

    for {params, message} <- [
          {[{"q", String.duplicate("9", 101)}], "q must be at most 100 characters long"},
          {[{"rat", "5g"}], "rat must be one of: lte_cat_m, nb_iot, lte, gsm"},
          {[{"rat", "LTE"}], "rat must be one of: lte_cat_m, nb_iot, lte, gsm"},
          {[{"rat", ""}], "rat must be one of: lte_cat_m, nb_iot, lte, gsm"},
          {[{"device_id", "nope"}], "device_id must be a valid UUID"},
          {[{"limit", "0"}], "limit must be an integer between 1 and 200"},
          {[{"limit", "201"}], "limit must be an integer between 1 and 200"},
          {[{"offset", "-1"}], "offset must be an integer between 0 and 1000000"},
          {[{"offset", "1000001"}], "offset must be an integer between 0 and 1000000"}
        ] do
      assert Admin.parse_cells_query(params) == {:error, message}, inspect(params)
    end
  end

  test "cell detail query" do
    assert Admin.parse_cell_detail_query([]) == {:ok, %{limit: 50}}
    assert Admin.parse_cell_detail_query([{"limit", "1"}]) == {:ok, %{limit: 1}}
    assert Admin.parse_cell_detail_query([{"limit", "200"}]) == {:ok, %{limit: 200}}

    for limit <- ["0", "201", "ten", ""] do
      assert Admin.parse_cell_detail_query([{"limit", limit}]) ==
               {:error, "limit must be an integer between 1 and 200"},
             limit
    end
  end

  test "cell key" do
    assert Admin.parse_cell_key("lte_cat_m", "999", "901", "4660", "1000001") ==
             {:ok, %{rat: "lte_cat_m", mcc: 999, mnc: 901, tac: 4660, cell_id: 1_000_001}}

    # Both ends of every bound; an MNC may be written with its leading zero.
    assert Admin.parse_cell_key("gsm", "0", "00", "0", "0") ==
             {:ok, %{rat: "gsm", mcc: 0, mnc: 0, tac: 0, cell_id: 0}}

    assert Admin.parse_cell_key("nb_iot", "999", "999", "65535", "268435455") ==
             {:ok, %{rat: "nb_iot", mcc: 999, mnc: 999, tac: 65_535, cell_id: 268_435_455}}

    for {segments, message} <- [
          {["5g", "999", "901", "1", "1"], "rat must be one of: lte_cat_m, nb_iot, lte, gsm"},
          {[<<0xFF>>, "999", "901", "1", "1"], "rat must be one of: lte_cat_m, nb_iot, lte, gsm"},
          {["lte", "1000", "901", "1", "1"], "mcc must be an integer between 0 and 999"},
          {["lte", "-1", "901", "1", "1"], "mcc must be an integer between 0 and 999"},
          {["lte", "999", "1000", "1", "1"], "mnc must be an integer between 0 and 999"},
          {["lte", "999", "901", "65536", "1"], "tac must be an integer between 0 and 65535"},
          {["lte", "999", "901", "0x1234", "1"], "tac must be an integer between 0 and 65535"},
          {["lte", "999", "901", "1", "268435456"],
           "cell_id must be an integer between 0 and 268435455"},
          {["lte", "999", "901", "1", "1.5"],
           "cell_id must be an integer between 0 and 268435455"},
          {["lte", "999", "901", "1", <<0xFF>>],
           "cell_id must be an integer between 0 and 268435455"}
        ] do
      assert apply(Admin, :parse_cell_key, segments) == {:error, message}, inspect(segments)
    end
  end

  # Cells ----------------------------------------------------------------------

  test "the band of an EARFCN" do
    # The first and last channel of every known range.
    for {first, last, band} <- [
          {0, 599, "B1"},
          {600, 1199, "B2"},
          {1200, 1949, "B3"},
          {1950, 2399, "B4"},
          {2400, 2649, "B5"},
          {2750, 3449, "B7"},
          {3450, 3799, "B8"},
          {5010, 5179, "B12"},
          {5180, 5279, "B13"},
          {5730, 5849, "B17"},
          {6150, 6449, "B20"},
          {8040, 8689, "B25"},
          {8690, 9039, "B26"},
          {9210, 9659, "B28"},
          {66_436, 67_335, "B66"},
          {68_586, 68_935, "B71"}
        ] do
      assert Admin.lte_band_for_earfcn(first) == band
      assert Admin.lte_band_for_earfcn(last) == band
    end

    # Between two ranges, past the last one, and no channel at all.
    for unknown <- [2650, 2749, 3800, 5009, 9040, 9209, 9660, 67_336, 262_143, -1, nil, "gsm"] do
      assert Admin.lte_band_for_earfcn(unknown) == nil, inspect(unknown)
    end
  end

  test "the eNodeB and sector of a cell identity" do
    for rat <- ["lte_cat_m", "nb_iot", "lte"] do
      assert Admin.enodeb_id(rat, 1_000_001) == 3906
      assert Admin.sector_id(rat, 1_000_001) == 65
      assert {Admin.enodeb_id(rat, 0), Admin.sector_id(rat, 0)} == {0, 0}
      # All 28 bits set: 20 bits of eNodeB id, 8 of sector.
      assert Admin.enodeb_id(rat, 268_435_455) == 1_048_575
      assert Admin.sector_id(rat, 268_435_455) == 255
    end

    assert Admin.enodeb_id("gsm", 1_000_001) == nil
    assert Admin.sector_id("gsm", 1_000_001) == nil
  end

  # Role patch -----------------------------------------------------------------

  defp role_patch(body) do
    with {:ok, request} <- body |> Jason.decode!() |> Admin.decode_role_patch() do
      Admin.validate_role_patch(request)
    end
  end

  test "role patch accepts exactly a role" do
    assert role_patch(~s({"role": "admin"})) == {:ok, %{role: :admin}}
    assert role_patch(~s({"role": "owner"})) == {:ok, %{role: :owner}}
    assert Admin.role_patch_fields() == ["role"]
  end

  test "role patch rejects anything else" do
    assert role_patch(~s({"role": "root"})) == {:error, "role must be one of: owner, admin"}
    assert role_patch(~s({"role": "Admin"})) == {:error, "role must be one of: owner, admin"}

    assert role_patch("{}") == {:error, "Request body must include at least one of: role"}

    assert role_patch(~s({"role": "admin", "email": "x@example.com"})) ==
             {:error, "Unknown field: email (allowed: role)"}

    assert role_patch(~s({"admin": true})) == {:error, "Unknown field: admin (allowed: role)"}

    # Wrong types are decode errors (`400` with the decoder's message).
    assert role_patch(~s({"role": null})) == {:error, {"String", "Nil", ["role"]}}
    assert role_patch(~s({"role": 1})) == {:error, {"String", "Int", ["role"]}}
    assert role_patch("[]") == {:error, {"Dict", "List", []}}
    assert role_patch(~s("admin")) == {:error, {"Dict", "String", []}}
  end

  # JSON -----------------------------------------------------------------------

  defp keys(%Jason.OrderedObject{values: values}), do: Enum.map(values, &elem(&1, 0))

  defp refute_secrets(json) do
    encoded = Jason.encode!(json)

    for secret <- @secrets do
      refute String.contains?(encoded, secret), "#{secret} leaked into #{encoded}"
    end

    encoded
  end

  # Rows as `InternetOfDogs.DB.Admin` builds them, with stray secret fields that
  # the serializers must ignore.
  defp owner_row(overrides \\ %{}) do
    Map.merge(
      %{
        id: @owner_id,
        email: "ana@example.com",
        display_name: "Ana",
        community_handle: nil,
        role: :admin,
        created_at: at(0),
        device_count: 2,
        active_session_count: 1,
        lost_device_count: 1,
        unacknowledged_alerts_count: 3,
        last_seen_at: at(60),
        password_hash: "$pbkdf2-sha256$i=600000$salt$hash",
        token_hash: String.duplicate("a", 64)
      },
      overrides
    )
  end

  defp device_row(overrides \\ %{}) do
    Map.merge(
      %{
        id: @device_id,
        name: "Luna",
        hardware_id: "hw-luna",
        owner: %{
          id: @owner_id,
          email: "ana@example.com",
          display_name: "Ana",
          community_handle: "Ana's",
          role: :owner,
          password_hash: "$pbkdf2-sha256$i=600000$salt$hash"
        },
        operational_status: :stale,
        has_token: true,
        battery_tier: :low,
        config: config(tracking_mode: :live),
        map_visibility: :lost_only,
        approximate_location: true,
        is_lost: true,
        lost_since: at(0),
        lost_expires_at: at(86_400),
        last_location: %{latitude: -34.6037, longitude: -58.3816, recorded_at: at(30)},
        active_safe_zones_count: 1,
        unacknowledged_alerts_count: 2,
        dead_letter_deliveries_count: 1,
        created_at: at(-100),
        token_hash: String.duplicate("b", 64),
        device_token: "ptk_" <> String.duplicate("c", 64)
      },
      overrides
    )
  end

  defp delivery_row do
    %{
      delivery: %{
        id: @other_id,
        owner_id: @owner_id,
        alert_id: "b0000000-0000-4000-8000-00000000000b",
        channel: :webhook,
        target_id: "c0000000-0000-4000-8000-00000000000c",
        idempotency_key: "b0000000-0000-4000-8000-00000000000b",
        status: :dead_letter,
        attempts: 3,
        max_attempts: 3,
        next_attempt_at: at(10),
        last_status_code: 500,
        last_error: "HTTP 500",
        created_at: at(5),
        delivered_at: nil,
        dead_lettered_at: at(9)
      },
      owner_email: "ana@example.com",
      owner_display_name: "Ana",
      device_id: @device_id,
      device_name: "Luna",
      alert_type: :low_battery,
      alert_message: "Luna battery is low (15%)",
      secret: "whsec_" <> String.duplicate("d", 64),
      auth: "push-auth-secret"
    }
  end

  # A cell as `InternetOfDogs.DB.Admin.list_cells/1` builds it. Synthetic: MCC
  # 999 is reserved for private networks, and the fixes are in the open ocean.
  defp cell_row(overrides \\ %{}) do
    Map.merge(
      %{
        rat: "lte_cat_m",
        mcc: 999,
        mnc: 901,
        tac: 4660,
        cell_id: 1_000_001,
        pcis: [101, 102],
        earfcns: [2500, 9260],
        primary_earfcn: 9260,
        observations_count: 3,
        devices_count: 2,
        neighbors_observations: 1,
        first_seen_at: at(0),
        last_seen_at: at(60),
        rsrp: %{min: -110, avg: -99.3, max: -90},
        rsrq: %{min: -15, avg: -14.5, max: -14},
        rssi: %{min: -70, avg: -69.0, max: -68},
        sinr: %{min: -1, avg: 0.5, max: 2},
        gnss_samples: 3,
        centroid_lat: -40.000123,
        centroid_lng: -30.000456,
        spread_radius_m: 12.4
      },
      overrides
    )
  end

  @cell_keys [
    "rat",
    "mcc",
    "mnc",
    "tac",
    "cell_id",
    "enodeb_id",
    "sector_id",
    "pcis",
    "earfcns",
    "band",
    "observations_count",
    "devices_count",
    "neighbors_observations",
    "first_seen_at",
    "last_seen_at",
    "rsrp",
    "rsrq",
    "rssi",
    "sinr",
    "gnss_samples",
    "centroid_lat",
    "centroid_lng",
    "spread_radius_m"
  ]

  test "cell summary JSON" do
    json = Admin.cell_summary_to_json(cell_row())
    assert keys(json) == @cell_keys

    assert Jason.decode!(Jason.encode!(json)) == %{
             "rat" => "lte_cat_m",
             "mcc" => 999,
             "mnc" => 901,
             "tac" => 4660,
             "cell_id" => 1_000_001,
             "enodeb_id" => 3906,
             "sector_id" => 65,
             "pcis" => [101, 102],
             "earfcns" => [2500, 9260],
             # Of the newest channel, not of the first listed one (B5).
             "band" => "B28",
             "observations_count" => 3,
             "devices_count" => 2,
             "neighbors_observations" => 1,
             "first_seen_at" => "2026-01-01T00:00:00Z",
             "last_seen_at" => "2026-01-01T00:01:00Z",
             "rsrp" => %{"min" => -110, "avg" => -99.3, "max" => -90},
             "rsrq" => %{"min" => -15, "avg" => -14.5, "max" => -14},
             "rssi" => %{"min" => -70, "avg" => -69.0, "max" => -68},
             "sinr" => %{"min" => -1, "avg" => 0.5, "max" => 2},
             "gnss_samples" => 3,
             "centroid_lat" => -40.000123,
             "centroid_lng" => -30.000456,
             "spread_radius_m" => 12.4
           }
  end

  test "a cell without radio values, fixes or an LTE identity" do
    none = %{min: nil, avg: nil, max: nil}

    bare =
      cell_row(%{
        pcis: [],
        earfcns: [],
        primary_earfcn: nil,
        rsrp: none,
        rsrq: none,
        rssi: none,
        sinr: none,
        gnss_samples: 0,
        centroid_lat: nil,
        centroid_lng: nil,
        spread_radius_m: nil
      })

    decoded = Jason.decode!(Jason.encode!(Admin.cell_summary_to_json(bare)))
    # Every key stays, as null.
    assert Enum.sort(Map.keys(decoded)) == Enum.sort(@cell_keys)
    assert decoded["band"] == nil
    assert decoded["rsrp"] == %{"min" => nil, "avg" => nil, "max" => nil}
    assert decoded["centroid_lat"] == nil and decoded["spread_radius_m"] == nil

    # A GSM cell has no eNodeB, sector or band, whatever channel it carries.
    gsm = Jason.decode!(Jason.encode!(Admin.cell_summary_to_json(cell_row(%{rat: "gsm"}))))
    assert gsm["enodeb_id"] == nil and gsm["sector_id"] == nil and gsm["band"] == nil
    assert gsm["earfcns"] == [2500, 9260]
  end

  test "cells page JSON" do
    page = %{
      summary: %{
        unique_cells: 7,
        total_observations: 40,
        unique_devices: 3,
        geolocated_cells: 6,
        avg_rsrp: -97.6
      },
      cells: [cell_row()],
      total: 7
    }

    {:ok, query} = Admin.parse_cells_query([{"limit", "1"}, {"offset", "2"}])
    json = Admin.cells_page_to_json(page, query)
    assert keys(json) == ["summary", "cells", "total", "limit", "offset"]

    decoded = Jason.decode!(Jason.encode!(json))

    assert decoded["summary"] == %{
             "unique_cells" => 7,
             "total_observations" => 40,
             "unique_devices" => 3,
             "geolocated_cells" => 6,
             "avg_rsrp" => -97.6
           }

    assert [%{"cell_id" => 1_000_001}] = decoded["cells"]
    assert {decoded["total"], decoded["limit"], decoded["offset"]} == {7, 1, 2}
  end

  test "cell detail JSON" do
    neighbor = %{earfcn: 9260, pci: 103, rsrp: -112, rsrq: nil, rssi: nil, sinr: nil}

    detail = %{
      cell: cell_row(),
      devices: [
        %{
          id: @device_id,
          name: "Luna",
          hardware_id: "hw-luna",
          owner_id: @owner_id,
          owner_name: "Ana",
          owner_email: "ana@example.com",
          observations_count: 2,
          avg_rsrp: -100.0,
          last_seen_at: at(60),
          token_hash: String.duplicate("b", 64)
        },
        %{
          id: @other_id,
          name: "Legacy",
          hardware_id: "hw-legacy",
          owner_id: nil,
          owner_name: nil,
          owner_email: nil,
          observations_count: 1,
          avg_rsrp: nil,
          last_seen_at: at(0)
        }
      ],
      observations: [
        %{
          id: "d0000000-0000-4000-8000-00000000000d",
          device_id: @device_id,
          device_name: "Luna",
          observed_at: at(60),
          received_at: at(61),
          pci: 101,
          earfcn: 9260,
          rsrp: -98,
          rsrq: -15,
          rssi: -68,
          sinr: -1,
          neighbors: [neighbor],
          latitude: -40.0,
          longitude: -30.0,
          accuracy_m: 6.2
        }
      ]
    }

    json = Admin.cell_detail_to_json(detail)
    assert keys(json) == ["cell", "devices", "observations"]
    decoded = Jason.decode!(refute_secrets(json))
    assert decoded["cell"] == Jason.decode!(Jason.encode!(Admin.cell_summary_to_json(cell_row())))

    assert decoded["devices"] == [
             %{
               "id" => @device_id,
               "name" => "Luna",
               "hardware_id" => "hw-luna",
               "owner_id" => @owner_id,
               "owner_name" => "Ana",
               "owner_email" => "ana@example.com",
               "observations_count" => 2,
               "avg_rsrp" => -100.0,
               "last_seen_at" => "2026-01-01T00:01:00Z"
             },
             %{
               "id" => @other_id,
               "name" => "Legacy",
               "hardware_id" => "hw-legacy",
               "owner_id" => nil,
               "owner_name" => nil,
               "owner_email" => nil,
               "observations_count" => 1,
               "avg_rsrp" => nil,
               "last_seen_at" => "2026-01-01T00:00:00Z"
             }
           ]

    assert decoded["observations"] == [
             %{
               "id" => "d0000000-0000-4000-8000-00000000000d",
               "device_id" => @device_id,
               "device_name" => "Luna",
               "observed_at" => "2026-01-01T00:01:00Z",
               "received_at" => "2026-01-01T00:01:01Z",
               "pci" => 101,
               "earfcn" => 9260,
               "rsrp" => -98,
               "rsrq" => -15,
               "rssi" => -68,
               "sinr" => -1,
               "neighbors" => [
                 %{
                   "earfcn" => 9260,
                   "pci" => 103,
                   "rsrp" => -112,
                   "rsrq" => nil,
                   "rssi" => nil,
                   "sinr" => nil
                 }
               ],
               "latitude" => -40.0,
               "longitude" => -30.0,
               "accuracy_m" => 6.2
             }
           ]
  end

  test "overview JSON" do
    json =
      Admin.overview_to_json(%{
        generated_at: at(0),
        owners_total: 5,
        admins_total: 1,
        active_sessions_total: 4,
        devices_total: 10,
        devices_by_status: %{online: 4, stale: 3, offline: 2, never_seen: 1},
        devices_lost_total: 2,
        devices_by_battery_tier: %{normal: 7, low: 2, critical: 1},
        alerts_unacknowledged_total: 6,
        deliveries_pending_total: 0,
        deliveries_dead_letter_total: 1
      })

    assert keys(json) == [
             "generated_at",
             "owners_total",
             "admins_total",
             "active_sessions_total",
             "devices_total",
             "devices_by_status",
             "devices_lost_total",
             "devices_by_battery_tier",
             "alerts_unacknowledged_total",
             "deliveries_pending_total",
             "deliveries_dead_letter_total"
           ]

    decoded = Jason.decode!(Jason.encode!(json))
    assert decoded["generated_at"] == "2026-01-01T00:00:00Z"

    assert decoded["devices_by_status"] == %{
             "online" => 4,
             "stale" => 3,
             "offline" => 2,
             "never_seen" => 1
           }

    assert keys(json.values |> List.keyfind("devices_by_status", 0) |> elem(1)) ==
             ["online", "stale", "offline", "never_seen"]

    assert decoded["devices_by_battery_tier"] == %{"normal" => 7, "low" => 2, "critical" => 1}
  end

  test "owner summary and detail JSON carry no secrets" do
    summary = Admin.owner_summary_to_json(owner_row())

    assert keys(summary) == [
             "id",
             "email",
             "display_name",
             "community_handle",
             "role",
             "created_at",
             "device_count",
             "active_session_count",
             "lost_device_count",
             "unacknowledged_alerts_count",
             "last_seen_at"
           ]

    refute_secrets(summary)
    decoded = Jason.decode!(Jason.encode!(summary))
    assert decoded["role"] == "admin"
    assert decoded["last_seen_at"] == "2026-01-01T00:01:00Z"

    assert Jason.decode!(
             Jason.encode!(Admin.owner_summary_to_json(owner_row(%{last_seen_at: nil})))
           )[
             "last_seen_at"
           ] == nil

    detail =
      Admin.owner_detail_to_json(
        Map.merge(owner_row(), %{
          latest_session_expires_at: at(604_800),
          webhooks_count: 2,
          active_webhooks_count: 1,
          push_subscriptions_count: 1,
          identities: [],
          devices: [device_row()]
        })
      )

    assert keys(detail) ==
             keys(summary) ++
               [
                 "latest_session_expires_at",
                 "webhooks_count",
                 "active_webhooks_count",
                 "push_subscriptions_count",
                 "identities",
                 "devices"
               ]

    refute_secrets(detail)
    decoded = Jason.decode!(Jason.encode!(detail))
    assert [%{"id" => @device_id}] = decoded["devices"]
    # An account without Google or Apple sign-in (password or demo only).
    assert decoded["identities"] == []
  end

  # Identities as `InternetOfDogs.DB.OAuth.list_identities_for_owner/1` returns them.
  @google_subject "109876543210987654321"
  @apple_subject "001234.0123456789abcdef0123456789abcdef.1234"

  defp identity(provider, subject, email, email_verified, seconds) do
    %{
      provider: provider,
      subject: subject,
      email: email,
      email_verified: email_verified,
      created_at: at(seconds)
    }
  end

  test "owner detail JSON lists linked identities without the provider subject" do
    identities = [
      identity(:google, @google_subject, "ana@example.com", true, 0),
      identity(:apple, @apple_subject, "x7k2p9qq4m@privaterelay.appleid.com", true, 90),
      identity(:apple, @apple_subject <> "-legacy", nil, false, 120)
    ]

    detail =
      Admin.owner_detail_to_json(
        Map.merge(owner_row(), %{
          latest_session_expires_at: nil,
          webhooks_count: 0,
          active_webhooks_count: 0,
          push_subscriptions_count: 0,
          identities: identities,
          devices: []
        })
      )

    encoded = refute_secrets(detail)
    # The subject identifies the member at the provider: never serialized.
    refute encoded =~ @google_subject
    refute encoded =~ @apple_subject
    refute encoded =~ "subject"

    [google, relay, no_email] = Jason.decode!(encoded)["identities"]

    assert google == %{
             "provider" => "google",
             "email" => "ana@example.com",
             "email_verified" => true,
             "created_at" => "2026-01-01T00:00:00Z"
           }

    # An Apple Private Relay address differs from the account's email.
    assert relay == %{
             "provider" => "apple",
             "email" => "x7k2p9qq4m@privaterelay.appleid.com",
             "email_verified" => true,
             "created_at" => "2026-01-01T00:01:30Z"
           }

    assert no_email == %{
             "provider" => "apple",
             "email" => nil,
             "email_verified" => false,
             "created_at" => "2026-01-01T00:02:00Z"
           }

    # Fixed key order, oldest identity first (as stored).
    assert keys(Admin.identity_to_json(hd(identities))) ==
             ["provider", "email", "email_verified", "created_at"]
  end

  test "device summary JSON" do
    summary = Admin.device_summary_to_json(device_row())

    assert keys(summary) == [
             "id",
             "name",
             "hardware_id",
             "owner",
             "operational_status",
             "tracking_mode",
             "battery_tier",
             "map_visibility",
             "approximate_location",
             "is_lost",
             "lost_since",
             "lost_expires_at",
             "last_location",
             "active_safe_zones_count",
             "unacknowledged_alerts_count",
             "dead_letter_deliveries_count",
             "created_at"
           ]

    refute_secrets(summary)
    decoded = Jason.decode!(Jason.encode!(summary))

    # The summary only names the owner.
    assert decoded["owner"] == %{
             "id" => @owner_id,
             "email" => "ana@example.com",
             "display_name" => "Ana"
           }

    assert decoded["operational_status"] == "stale"
    assert decoded["tracking_mode"] == "live"
    assert decoded["battery_tier"] == "low"
    assert decoded["is_lost"] == true

    assert decoded["last_location"] == %{
             "latitude" => -34.6037,
             "longitude" => -58.3816,
             "recorded_at" => "2026-01-01T00:00:30Z"
           }

    # Legacy ownerless devices and collars never seen.
    ownerless =
      Jason.decode!(
        Jason.encode!(
          Admin.device_summary_to_json(
            device_row(%{
              owner: nil,
              last_location: nil,
              operational_status: :never_seen,
              is_lost: false,
              lost_since: nil,
              lost_expires_at: nil
            })
          )
        )
      )

    assert ownerless["owner"] == nil
    assert ownerless["last_location"] == nil
    assert ownerless["operational_status"] == "never_seen"
    assert ownerless["lost_since"] == nil
  end

  test "device detail JSON" do
    alert = %{
      id: "d0000000-0000-4000-8000-00000000000d",
      device_id: @device_id,
      safe_zone_id: nil,
      alert_type: :low_battery,
      message: "Luna battery is low (15%)",
      latitude: -34.6,
      longitude: -58.4,
      recorded_at: at(30),
      created_at: at(31),
      acknowledged_at: nil
    }

    zone = %{
      id: "e0000000-0000-4000-8000-00000000000e",
      device_id: @device_id,
      name: "Home",
      geometry: {:circle, -34.6, -58.4, 100.0},
      active: true,
      created_at: at(0)
    }

    telemetry = %{
      device_id: @device_id,
      recorded_at: at(30),
      received_at: at(31),
      latitude: -34.6037,
      longitude: -58.3816,
      altitude_m: nil,
      accuracy_m: 5.0,
      speed_mps: nil,
      battery_pct: 15,
      signal_rssi: -70
    }

    detail =
      Admin.device_detail_to_json(%{
        device: device_row(),
        latest_telemetry: telemetry,
        safe_zones: [zone],
        recent_alerts: [alert],
        recent_deliveries: [delivery_row()]
      })

    summary_keys = keys(Admin.device_summary_to_json(device_row()))

    assert keys(detail) ==
             summary_keys ++
               [
                 "has_token",
                 "config",
                 "latest_telemetry",
                 "safe_zones",
                 "recent_alerts",
                 "recent_deliveries"
               ]

    refute_secrets(detail)
    decoded = Jason.decode!(Jason.encode!(detail))

    # The detail also shows the owner's handle and role.
    assert decoded["owner"] == %{
             "id" => @owner_id,
             "email" => "ana@example.com",
             "display_name" => "Ana",
             "community_handle" => "Ana's",
             "role" => "owner"
           }

    assert decoded["has_token"] == true
    assert decoded["config"]["tracking_mode"] == "live"
    assert decoded["config"]["device_id"] == @device_id
    assert decoded["latest_telemetry"]["battery_pct"] == 15
    assert [%{"name" => "Home", "shape" => "circle"}] = decoded["safe_zones"]
    assert [%{"alert_type" => "low_battery"}] = decoded["recent_alerts"]
    assert [%{"status" => "dead_letter", "device_name" => "Luna"}] = decoded["recent_deliveries"]

    empty =
      Admin.device_detail_to_json(%{
        device: device_row(%{has_token: false}),
        latest_telemetry: nil,
        safe_zones: [],
        recent_alerts: [],
        recent_deliveries: []
      })

    decoded = Jason.decode!(Jason.encode!(empty))
    assert decoded["latest_telemetry"] == nil
    assert decoded["has_token"] == false
  end

  test "delivery JSON adds whose it is to the owner's delivery fields" do
    json = Admin.delivery_to_json(delivery_row())

    assert keys(json) == [
             "id",
             "owner_id",
             "owner_email",
             "owner_display_name",
             "device_id",
             "device_name",
             "alert_type",
             "alert_message",
             "alert_id",
             "channel",
             "target_id",
             "idempotency_key",
             "status",
             "attempts",
             "max_attempts",
             "next_attempt_at",
             "last_status_code",
             "last_error",
             "created_at",
             "delivered_at",
             "dead_lettered_at"
           ]

    refute_secrets(json)
    decoded = Jason.decode!(Jason.encode!(json))
    assert decoded["id"] == @other_id
    assert decoded["alert_type"] == "low_battery"
    # Final deliveries have no next attempt, as in the owner's listing.
    assert decoded["next_attempt_at"] == nil
    assert decoded["dead_lettered_at"] == "2026-01-01T00:00:09Z"
  end

  test "audit log JSON sorts the metadata keys" do
    json =
      Admin.audit_log_to_json(%{
        id: @other_id,
        actor_owner_id: @owner_id,
        actor_email: "ops@example.com",
        action: :owner_role_changed,
        target_type: :owner,
        target_id: @device_id,
        metadata: %{
          "target_email" => "ana@example.com",
          "new_role" => "admin",
          "previous_role" => "owner"
        },
        created_at: at(0)
      })

    assert keys(json) == [
             "id",
             "actor_owner_id",
             "actor_email",
             "action",
             "target_type",
             "target_id",
             "metadata",
             "created_at"
           ]

    metadata = json.values |> List.keyfind("metadata", 0) |> elem(1)
    assert keys(metadata) == ["new_role", "previous_role", "target_email"]

    decoded = Jason.decode!(Jason.encode!(json))
    assert decoded["action"] == "owner_role_changed"
    assert decoded["target_type"] == "owner"

    # The actor's account may be gone (ON DELETE SET NULL).
    orphan =
      Admin.audit_log_to_json(%{
        id: @other_id,
        actor_owner_id: nil,
        actor_email: "former@example.com",
        action: :delivery_retried,
        target_type: :delivery,
        target_id: @other_id,
        metadata: %{},
        created_at: at(0)
      })

    assert Jason.decode!(Jason.encode!(orphan))["actor_owner_id"] == nil
  end

  test "page JSON" do
    json = Admin.page_to_json("owners", [1, 2], 7, 2, 4)
    assert keys(json) == ["owners", "total", "limit", "offset"]

    assert Jason.decode!(Jason.encode!(json)) == %{
             "owners" => [1, 2],
             "total" => 7,
             "limit" => 2,
             "offset" => 4
           }
  end
end
