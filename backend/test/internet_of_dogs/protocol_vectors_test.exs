defmodule InternetOfDogs.ProtocolVectorsTest do
  @moduledoc """
  The collar-backend protocol vectors in `protocol/vectors/` (shared with the
  firmware's `cargo test`), checked against this backend: it decodes and
  validates the exact bytes the firmware encodes, reads the piggybacked
  `config` of every upload response vector, and agrees with the vectors on
  `DeviceConfig` bounds and rules, battery tiers and alerts, and the HTTP
  status codes it emits.

  The vectors are the authority (`protocol/README.md`). Every vector of every
  file is checked.
  """

  use ExUnit.Case, async: true

  import ExUnit.CaptureLog

  alias InternetOfDogs.Domain.{
    Alert,
    Battery,
    CellObservation,
    DeviceConfig,
    Telemetry,
    TelemetryBatch,
    Time
  }

  alias InternetOfDogsWeb.{JsonBody, Responses, TelemetryController}

  # `mix test` runs in `backend/`; the vectors live at the repository
  # root (`/repo/protocol/vectors` in the Docker test stage).
  @vectors_dir Path.expand("../../../protocol/vectors", __DIR__)

  @vector_files ~w(battery_tiers.json device_config.json status_outcomes.json
                   telemetry_batch.json telemetry_single.json upload_responses.json)

  @telemetry_device "6f1e3c52-9a4b-4c2d-8e7f-0123456789ab"

  # Loading -------------------------------------------------------------------

  defp load(name), do: @vectors_dir |> Path.join(name) |> File.read!() |> Jason.decode!()

  defp ts(seconds), do: Time.from_unix_seconds(seconds)

  defp number(value) when is_integer(value), do: value * 1.0
  defp number(value) when is_float(value), do: value

  defp optional_number(nil), do: nil
  defp optional_number(value), do: number(value)

  test "every vector file is present and covered by this suite" do
    on_disk = @vectors_dir |> File.ls!() |> Enum.filter(&String.ends_with?(&1, ".json"))
    assert Enum.sort(on_disk) == Enum.sort(@vector_files)
  end

  # Telemetry points ------------------------------------------------------------

  # A telemetry point as the vectors describe it: either a firmware input
  # (`fix`) or what the backend must decode (`expected_decoded`). A
  # `recorded_at_unix` of `nil` means "stamped by the backend clock".
  defp vector_point(object) do
    %{
      recorded_at_unix: object["recorded_at_unix"],
      latitude: number(Map.fetch!(object, "latitude")),
      longitude: number(Map.fetch!(object, "longitude")),
      altitude_m: optional_number(object["altitude_m"]),
      accuracy_m: optional_number(object["accuracy_m"]),
      speed_mps: optional_number(object["speed_mps"]),
      battery_pct: object["battery_pct"],
      signal_rssi: object["signal_rssi"]
    }
  end

  defp vector_fix(object),
    do: %{
      point: vector_point(object),
      recorded_at_rfc3339: Map.fetch!(object, "recorded_at_rfc3339")
    }

  defp to_point(point) do
    %{
      recorded_at_unix: point.recorded_at && Time.to_unix_seconds(point.recorded_at),
      latitude: point.latitude,
      longitude: point.longitude,
      altitude_m: point.altitude_m,
      accuracy_m: point.accuracy_m,
      speed_mps: point.speed_mps,
      battery_pct: point.battery_pct,
      signal_rssi: point.signal_rssi
    }
  end

  # The firmware input and the decoded point agree on everything but the
  # rounding of measurements, which may only change their value, never their
  # presence.
  defp assert_matches_fix(decoded, fix, context) do
    input = fix.point
    assert decoded.recorded_at_unix == input.recorded_at_unix, context
    assert is_integer(input.recorded_at_unix), context

    assert Time.parse_rfc3339(fix.recorded_at_rfc3339) == {:ok, ts(input.recorded_at_unix)},
           context

    assert decoded.latitude == input.latitude, context
    assert decoded.longitude == input.longitude, context
    assert is_nil(decoded.altitude_m) == is_nil(input.altitude_m), context
    assert is_nil(decoded.accuracy_m) == is_nil(input.accuracy_m), context
    assert is_nil(decoded.speed_mps) == is_nil(input.speed_mps), context
    assert decoded.battery_pct == input.battery_pct, context
    assert decoded.signal_rssi == input.signal_rssi, context
  end

  defp parse(text, decoder) do
    case Jason.decode(text) do
      {:ok, json} -> decoder.(json)
      {:error, _} -> {:error, :invalid_json}
    end
  end

  # How a request vector fared: `"decode"` or `"validate"` (where it was
  # rejected), or `"accepted"`.
  defp rejection_stage({:error, _}, _validate), do: "decode"

  defp rejection_stage({:ok, request}, validate) do
    case validate.(request) do
      {:ok, _} -> "accepted"
      {:error, _} -> "validate"
    end
  end

  # telemetry_single.json -------------------------------------------------------

  defp base_request do
    %{
      device_id: @telemetry_device,
      recorded_at: nil,
      latitude: 0.0,
      longitude: 0.0,
      altitude_m: nil,
      accuracy_m: nil,
      speed_mps: nil,
      battery_pct: nil,
      signal_rssi: nil,
      cell: nil
    }
  end

  defp accepts?(request), do: match?({:ok, _}, Telemetry.validate(request, ts(1_797_258_600)))

  test "telemetry_single.json constants" do
    constants = load("telemetry_single.json")["constants"]
    base = base_request()
    assert Telemetry.max_clock_skew_minutes() == constants["max_clock_skew_minutes"]

    battery_min = constants["battery_pct_min"]
    battery_max = constants["battery_pct_max"]
    assert accepts?(%{base | battery_pct: battery_min})
    assert accepts?(%{base | battery_pct: battery_max})
    refute accepts?(%{base | battery_pct: battery_min - 1})
    refute accepts?(%{base | battery_pct: battery_max + 1})

    rssi_min = constants["signal_rssi_min"]
    rssi_max = constants["signal_rssi_max"]
    assert accepts?(%{base | signal_rssi: rssi_min})
    assert accepts?(%{base | signal_rssi: rssi_max})
    refute accepts?(%{base | signal_rssi: rssi_min - 1})
    refute accepts?(%{base | signal_rssi: rssi_max + 1})

    lat_min = number(constants["latitude_min"])
    lat_max = number(constants["latitude_max"])
    assert accepts?(%{base | latitude: lat_min})
    assert accepts?(%{base | latitude: lat_max})
    refute accepts?(%{base | latitude: lat_min - 0.000001})
    refute accepts?(%{base | latitude: lat_max + 0.000001})

    lon_min = number(constants["longitude_min"])
    lon_max = number(constants["longitude_max"])
    assert accepts?(%{base | longitude: lon_min})
    assert accepts?(%{base | longitude: lon_max})
    refute accepts?(%{base | longitude: lon_min - 0.000001})
    refute accepts?(%{base | longitude: lon_max + 0.000001})
  end

  test "telemetry_single.json firmware_encoded" do
    cases = load("telemetry_single.json")["firmware_encoded"]
    assert length(cases) >= 5

    for vector <- cases do
      name = vector["name"]
      fix = vector_fix(vector["fix"])
      expected = vector_point(vector["expected_decoded"])
      device_id = get_in(vector, ["fix", "device_id"])

      assert {:ok, request} = parse(vector["expected_json"], &Telemetry.decode_request/1), name
      assert request.device_id == device_id, name
      assert request.recorded_at == fix.recorded_at_rfc3339, name

      assert {:ok, point} = Telemetry.validate(request, ts(vector["reference_now_unix"])), name
      assert point.device_id == device_id, name
      assert to_point(point) == expected, name
      assert_matches_fix(expected, fix, name)
    end
  end

  test "telemetry_single.json optional_null_equivalents" do
    cases = load("telemetry_single.json")["optional_null_equivalents"]
    assert length(cases) >= 3

    for vector <- cases do
      name = vector["name"]
      assert {:ok, with_nulls} = parse(vector["request_json"], &Telemetry.decode_request/1), name

      assert {:ok, omitted} =
               parse(vector["equivalent_omitted_json"], &Telemetry.decode_request/1),
             name

      assert with_nulls == omitted, name
      assert {:ok, point} = Telemetry.validate(with_nulls, ts(vector["reference_now_unix"])), name
      assert to_point(point) == vector_point(vector["expected_decoded"]), name
    end
  end

  test "telemetry_single.json invalid_requests" do
    cases = load("telemetry_single.json")["invalid_requests"]
    assert length(cases) >= 13

    for vector <- cases do
      now = ts(vector["reference_now_unix"])

      stage =
        rejection_stage(
          parse(vector["request_json"], &Telemetry.decode_request/1),
          &Telemetry.validate(&1, now)
        )

      assert stage == vector["rejected_by"], vector["name"]
    end
  end

  # telemetry_batch.json --------------------------------------------------------

  # Identifies a point independently of the `recorded_at` stamping done by
  # `in_chronological_order/2`.
  defp identity(point), do: {point.latitude, point.longitude, point.battery_pct}

  defp assert_order(points, order_index, now, context) do
    sorted = TelemetryBatch.in_chronological_order(points, now)

    assert Enum.map(sorted, &identity/1) ==
             Enum.map(order_index, &identity(Enum.at(points, &1))),
           context

    sorted
  end

  test "telemetry_batch.json constants" do
    constants = load("telemetry_batch.json")["constants"]
    max_points = constants["backend_max_points"]
    assert TelemetryBatch.max_points() == max_points
    assert constants["firmware_max_batch_fixes"] <= max_points

    point = %{base_request() | latitude: -34.6037}

    valid? = fn count ->
      batch = %{device_id: @telemetry_device, points: List.duplicate(point, count), cell: nil}
      match?({:ok, _}, TelemetryBatch.validate(batch, ts(1_797_258_600)))
    end

    assert valid?.(1)
    assert valid?.(max_points)
    refute valid?.(max_points + 1)
    refute valid?.(0)
  end

  test "telemetry_batch.json firmware_encoded" do
    cases = load("telemetry_batch.json")["firmware_encoded"]
    assert length(cases) >= 7

    for vector <- cases do
      name = vector["name"]
      now = ts(vector["reference_now_unix"])
      device_id = vector["device_id"]
      fixes = Enum.map(vector["fixes"], &vector_fix/1)
      expected_points = Enum.map(vector["expected_decoded_points"], &vector_point/1)
      packed = vector["expected_packed"]

      assert {:ok, request} = parse(vector["expected_json"], &TelemetryBatch.decode_request/1),
             name

      assert request.device_id == device_id, name
      assert Enum.all?(request.points, &(&1.device_id == device_id)), name

      assert {:ok, batch} = TelemetryBatch.validate(request, now), name
      assert batch.device_id == device_id, name
      assert length(batch.points) == packed, name
      assert Enum.map(batch.points, &to_point/1) == expected_points, name

      # The points are the packed prefix of the firmware's fixes, in order.
      expected_points
      |> Enum.zip(Enum.take(fixes, packed))
      |> Enum.each(fn {point, fix} -> assert_matches_fix(point, fix, name) end)

      sorted = assert_order(batch.points, vector["expected_chronological_order_index"], now, name)

      assert Enum.map(sorted, &Time.to_unix_seconds(&1.recorded_at)) ==
               vector["expected_chronological_order_unix"],
             name
    end
  end

  test "telemetry_batch.json optional_null_batches" do
    cases = load("telemetry_batch.json")["optional_null_batches"]
    assert length(cases) >= 2

    for vector <- cases do
      name = vector["name"]
      now = ts(vector["reference_now_unix"])

      assert {:ok, request} = parse(vector["request_json"], &TelemetryBatch.decode_request/1),
             name

      assert {:ok, batch} = TelemetryBatch.validate(request, now), name

      assert Enum.map(batch.points, &to_point/1) ==
               Enum.map(vector["expected_points"], &vector_point/1),
             name

      assert_order(batch.points, vector["expected_chronological_order_index"], now, name)
    end
  end

  test "telemetry_batch.json invalid_batches" do
    cases = load("telemetry_batch.json")["invalid_batches"]
    assert length(cases) >= 6
    # The pre-M3 firmware shape is among them.
    assert Enum.any?(cases, &(&1["name"] == "bare_json_array"))

    for vector <- cases do
      name = vector["name"]
      now = ts(vector["reference_now_unix"])
      decoded = parse(vector["request_json"], &TelemetryBatch.decode_request/1)
      stage = rejection_stage(decoded, &TelemetryBatch.validate(&1, now))
      assert stage == vector["rejected_by"], name

      case {vector["expected_error_prefix"], decoded} do
        {nil, _} ->
          :ok

        {prefix, {:ok, request}} ->
          assert {:error, message} = TelemetryBatch.validate(request, now), name
          assert String.starts_with?(message, prefix), name

        {_prefix, {:error, _}} ->
          flunk(name <> ": did not decode")
      end
    end
  end

  # The optional `cell` of both telemetry requests (section 3.3) ------------------

  @cell_files [
    {"telemetry_single.json", Telemetry},
    {"telemetry_batch.json", TelemetryBatch}
  ]

  # Decodes and validates a request vector with `module`; the vectors list
  # every optional field, so a missing or extra one shows.
  defp accepted_request(module, vector, key) do
    name = vector["name"]
    now = ts(vector["reference_now_unix"])
    assert {:ok, request} = parse(vector[key], &module.decode_request/1), name
    assert {:ok, valid} = module.validate(request, now), name
    valid
  end

  # A cell with the vectors' string keys (`null` for `nil`).
  defp cell_to_vector(nil), do: nil

  defp cell_to_vector(cell) do
    string_keys = &Map.new(&1, fn {key, value} -> {Atom.to_string(key), value} end)
    cell |> string_keys.() |> Map.update!("neighbors", fn list -> Enum.map(list, string_keys) end)
  end

  test "cell constants" do
    for {file, _module} <- @cell_files do
      constants = load(file)["constants"]
      assert constants["cell_rats"] == CellObservation.rats(), file
      assert constants["cell_max_neighbors"] == CellObservation.max_neighbors(), file

      assert constants["cell_bounds"] ==
               Map.new(CellObservation.bounds(), fn {field, {min, max}} ->
                 {Atom.to_string(field), [min, max]}
               end),
             file
    end
  end

  test "cell_firmware_encoded: the backend decodes the cell the firmware sent" do
    for {file, module} <- @cell_files do
      cases = load(file)["cell_firmware_encoded"]
      assert length(cases) >= 2, file

      for vector <- cases do
        name = file <> ": " <> vector["name"]
        valid = accepted_request(module, vector, "expected_json")
        assert cell_to_vector(valid.cell) == vector["expected_decoded_cell"], name

        # What the firmware was given is what the backend decodes: nothing
        # was trimmed, and only the identity is guaranteed to be present.
        decoded = vector["expected_decoded_cell"]

        for {field, value} <- vector["cell"], field != "neighbors" do
          assert decoded[field] == value, name <> ": " <> field
        end

        assert length(vector["cell"]["neighbors"] || []) == length(decoded["neighbors"]), name
        # The cell comes last, and the firmware never writes null.
        refute vector["expected_json"] =~ "null", name
        %Jason.OrderedObject{values: members} = ordered(vector["expected_json"])
        assert {"cell", _} = List.last(members), name
      end
    end
  end

  defp ordered(json), do: Jason.decode!(json, objects: :ordered_objects)

  test "telemetry_single.json cell_firmware_encoded: the point is unchanged by the cell" do
    for vector <- load("telemetry_single.json")["cell_firmware_encoded"] do
      point = accepted_request(Telemetry, vector, "expected_json")
      assert to_point(point) == vector_point(vector["expected_decoded"]), vector["name"]

      assert_matches_fix(to_point(point), vector_fix(vector["fix"]), vector["name"])
    end
  end

  test "telemetry_batch.json cell_firmware_encoded: the points are unchanged by the cell" do
    for vector <- load("telemetry_batch.json")["cell_firmware_encoded"] do
      name = vector["name"]
      now = ts(vector["reference_now_unix"])
      batch = accepted_request(TelemetryBatch, vector, "expected_json")
      packed = vector["expected_packed"]

      assert batch.device_id == vector["device_id"], name
      assert length(batch.points) == packed, name

      assert Enum.map(batch.points, &to_point/1) ==
               Enum.map(vector["expected_decoded_points"], &vector_point/1),
             name

      batch.points
      |> Enum.zip(vector["fixes"])
      |> Enum.each(fn {point, fix} ->
        assert_matches_fix(to_point(point), vector_fix(fix), name)
      end)

      sorted = assert_order(batch.points, vector["expected_chronological_order_index"], now, name)

      assert Enum.map(sorted, &Time.to_unix_seconds(&1.recorded_at)) ==
               vector["expected_chronological_order_unix"],
             name
    end
  end

  test "cell_null_equivalents: null, [] and absent are the same" do
    for {file, module} <- @cell_files do
      cases = load(file)["cell_null_equivalents"]
      assert length(cases) >= 4, file

      for vector <- cases do
        name = file <> ": " <> vector["name"]
        with_nulls = accepted_request(module, vector, "request_json")
        assert with_nulls == accepted_request(module, vector, "equivalent_omitted_json"), name
        assert cell_to_vector(with_nulls.cell) == vector["expected_decoded_cell"], name
      end
    end
  end

  test "invalid_cells are rejected at the recorded stage, naming the cell" do
    for {file, module} <- @cell_files do
      cases = load(file)["invalid_cells"]
      assert length(cases) >= 10, file

      for vector <- cases do
        name = file <> ": " <> vector["name"]
        now = ts(vector["reference_now_unix"])
        decoded = parse(vector["request_json"], &module.decode_request/1)
        assert rejection_stage(decoded, &module.validate(&1, now)) == vector["rejected_by"], name

        case decoded do
          {:error, {_expected, _found, path}} ->
            assert hd(path) == "cell", name

          {:ok, request} ->
            assert {:error, message} = module.validate(request, now), name
            assert String.starts_with?(message, vector["expected_error_prefix"]), name
        end
      end
    end
  end

  test "every cell bound has an invalid vector on each side" do
    names = MapSet.new(load("telemetry_batch.json")["invalid_cells"], & &1["name"])

    for {field, _bounds} <- CellObservation.bounds(), side <- ["below_min", "above_max"] do
      assert "cell_#{field}_#{side}" in names
    end
  end

  # DeviceConfig ----------------------------------------------------------------

  # Builds a `DeviceConfig` from a vector object without going through
  # `DeviceConfig.decode/1`, so the decoder itself is under test.
  defp vector_config(object) do
    {:ok, device_id} = InternetOfDogs.Domain.Uuid.parse(Map.fetch!(object, "device_id"))

    tracking_mode =
      case Map.fetch!(object, "tracking_mode") do
        "normal" -> :normal
        "live" -> :live
        "eco" -> :eco
        other -> flunk("unknown tracking_mode " <> other)
      end

    ints =
      for {field, _bounds} <- DeviceConfig.bounds(), into: %{} do
        value = Map.fetch!(object, Atom.to_string(field))
        true = is_integer(value)
        {field, value}
      end

    config_version = Map.fetch!(object, "config_version")
    true = is_integer(config_version)

    struct!(
      DeviceConfig,
      Map.merge(ints, %{
        device_id: device_id,
        config_version: config_version,
        tracking_mode: tracking_mode
      })
    )
  end

  test "device_config.json bounds" do
    bounds = load("device_config.json")["bounds"]
    assert map_size(bounds) == length(DeviceConfig.bounds())

    for {field, {min, max}} <- DeviceConfig.bounds() do
      assert Map.fetch(bounds, Atom.to_string(field)) == {:ok, [min, max]}, Atom.to_string(field)
    end
  end

  test "device_config.json defaults" do
    device_id = "0f8fad5b-d9cb-469f-a165-70867728950e"
    defaults = load("device_config.json")["defaults"]
    backend_version = defaults["backend_default_config_version"]
    firmware_version = defaults["firmware_default_config_version"]

    expected =
      vector_config(
        Map.merge(defaults, %{"device_id" => device_id, "config_version" => backend_version})
      )

    assert DeviceConfig.default(device_id) == expected
    assert DeviceConfig.validate(expected) == {:ok, expected}
    # The first configuration a collar receives is newer than its own.
    assert backend_version > firmware_version
  end

  test "device_config.json tracking_modes" do
    modes = load("device_config.json")["tracking_modes"]
    assert length(modes["valid"]) == 3

    for mode <- modes["valid"] do
      assert {:ok, parsed} = DeviceConfig.mode_from_string(mode), mode
      assert DeviceConfig.mode_to_string(parsed) == mode
      assert parse(Jason.encode!(mode), &DeviceConfig.decode_mode/1) == {:ok, parsed}
    end

    for mode <- modes["invalid"] do
      assert {:error, _} = DeviceConfig.mode_from_string(mode), inspect(mode)
      assert {:error, _} = parse(Jason.encode!(mode), &DeviceConfig.decode_mode/1), inspect(mode)
    end
  end

  test "device_config.json validation_cases" do
    cases = load("device_config.json")["validation_cases"]
    bounds = DeviceConfig.bounds()

    boundaries =
      for vector <- cases, reduce: MapSet.new() do
        seen ->
          name = vector["name"]
          config = vector_config(vector["config"])
          # The backend decoder reads the vector as the firmware does.
          assert DeviceConfig.decode(vector["config"]) == {:ok, config}, name
          valid = vector["valid"]
          assert match?({:ok, _}, DeviceConfig.validate(config)) == valid, name

          if valid do
            # Valid configs survive the backend's own encoding.
            assert parse(Jason.encode!(DeviceConfig.to_json(config)), &DeviceConfig.decode/1) ==
                     {:ok, config},
                   name
          end

          case vector["boundary"] do
            nil ->
              seen

            %{"field" => field, "point" => point} ->
              key = String.to_existing_atom(field)
              {min, max} = Keyword.fetch!(bounds, key)

              expected =
                case point do
                  "min" -> min
                  "max" -> max
                  "below_min" -> min - 1
                  "above_max" -> max + 1
                  other -> flunk(name <> ": unknown point " <> other)
                end

              assert Map.fetch!(config, key) == expected, name
              assert valid == point in ["min", "max"], name
              MapSet.put(seen, {field, point})
          end
      end

    # Every bounded field at min, max, min - 1 and max + 1.
    assert MapSet.size(boundaries) == 4 * length(bounds)
  end

  test "device_config.json update_cases" do
    cases = load("device_config.json")["update_cases"]
    assert cases != []

    for vector <- cases do
      current = vector_config(vector["current"])
      candidate = vector_config(vector["candidate"])

      # The collar's documented rule (DeviceConfig::check_update), with the
      # backend's validator: valid, same device, strictly newer.
      verdict =
        case {DeviceConfig.validate(candidate), candidate.device_id == current.device_id,
              candidate.config_version > current.config_version} do
          {{:error, _}, _, _} -> "invalid"
          {{:ok, _}, false, _} -> "device_id_mismatch"
          {{:ok, _}, true, false} -> "stale_version"
          {{:ok, _}, true, true} -> "accepted"
        end

      assert verdict == vector["expected"], vector["name"]
    end
  end

  # upload_responses.json -------------------------------------------------------

  # The top-level members `TelemetryController` emits, and the status.
  defp response_shape("single_201"),
    do: {201, ["telemetry", "geofence_status", "alerts_triggered", "config"]}

  defp response_shape("single_409"), do: {409, ["error", "config"]}

  defp response_shape("batch_201"),
    do:
      {201,
       ["accepted", "duplicates", "telemetry", "geofence_status", "alerts_triggered", "config"]}

  defp response_shape("batch_409"), do: {409, ["error", "accepted", "duplicates", "config"]}

  defp status_cases do
    for row <- load("status_outcomes.json")["cases"] do
      {row["http_status"], row["expected_outcome"], row["is_ack"]}
    end
  end

  # The `device_id` of every echoed `telemetry` row (a single object or an
  # array) and every `alerts_triggered` entry of an upload response.
  defp echoed_device_ids(response) do
    telemetry =
      case Map.get(response, "telemetry", []) do
        rows when is_list(rows) -> Enum.map(rows, &Map.fetch!(&1, "device_id"))
        %{"device_id" => device_id} -> [device_id]
      end

    alerts = response |> Map.get("alerts_triggered", []) |> Enum.map(&Map.fetch!(&1, "device_id"))
    telemetry ++ alerts
  end

  test "upload_responses.json valid_responses" do
    cases = load("upload_responses.json")["valid_responses"]
    statuses = status_cases()
    assert length(cases) >= 6

    for vector <- cases do
      name = vector["name"]
      expected_config = vector_config(vector["expected_config"])
      response = Jason.decode!(vector["response_json"])

      assert DeviceConfig.decode(response["config"]) == {:ok, expected_config}, name
      assert DeviceConfig.validate(expected_config) == {:ok, expected_config}, name

      # One device per response: every echoed telemetry row and alert names
      # the config's device, or the collar's `DeviceConfig::check_update`
      # would reject its own answer with `DeviceIdMismatch`.
      assert Enum.reject(echoed_device_ids(response), &(&1 == expected_config.device_id)) == [],
             name

      {status, keys} = response_shape(vector["shape"])
      assert vector["http_status"] == status, name
      assert vector["expected_top_level_keys"] == keys, name
      assert MapSet.new(Map.keys(response)) == MapSet.new(keys), name

      # The outcome agrees with the status classification table.
      assert Enum.any?(statuses, fn {row_status, outcome, is_ack} ->
               row_status == vector["http_status"] and outcome == vector["expected_outcome"] and
                 is_ack
             end),
             name

      # Canonical: the config member is exactly `to_json` and comes last.
      canonical_tail =
        ~s(,"config":) <> Jason.encode!(DeviceConfig.to_json(expected_config)) <> "}"

      assert String.ends_with?(vector["response_json"], canonical_tail) ==
               vector["canonical_backend_config_json"],
             name
    end
  end

  test "upload_responses.json invalid_config_responses" do
    cases = load("upload_responses.json")["invalid_config_responses"]
    checked = Enum.filter(cases, & &1["backend_rejects_config"])
    assert length(checked) >= 5

    for vector <- checked do
      name = vector["name"]
      # Well-formed JSON with a `config` object...
      assert {:ok, %{"config" => config}} = Jason.decode(vector["response_json"]), name
      assert is_map(config), name

      # ...that the backend's decoder or validator rejects.
      rejected =
        case DeviceConfig.decode(config) do
          {:error, _} -> true
          {:ok, decoded} -> match?({:error, _}, DeviceConfig.validate(decoded))
        end

      assert rejected, name
    end
  end

  # battery_tiers.json ----------------------------------------------------------

  defp tier(name) do
    {:ok, tier} = Battery.tier_from_string(name)
    tier
  end

  defp alert_name({:advance, _tier, alert_type}) when alert_type != nil,
    do: Alert.type_to_string(alert_type)

  defp alert_name(_decision), do: nil

  test "battery_tiers.json thresholds" do
    thresholds = load("battery_tiers.json")["thresholds"]

    assert thresholds == %{
             "critical_battery_pct" => Battery.critical_battery_pct(),
             "critical_exit_pct" => Battery.critical_exit_pct(),
             "low_battery_pct" => Battery.low_battery_pct(),
             "low_exit_pct" => Battery.low_exit_pct()
           }
  end

  test "battery_tiers.json transitions" do
    cases = load("battery_tiers.json")["transitions"]
    assert length(cases) == 36

    for vector <- cases do
      context = "#{vector["from"]} at #{vector["battery_pct"]}"
      # The wire carries no charging flag; these vectors are all on battery.
      refute vector["charging"], context
      from = tier(vector["from"])
      next = Battery.next_tier(from, vector["battery_pct"])
      assert Battery.tier_to_string(next) == vector["expected_tier"], context

      decision = Battery.decide(from, ts(1_797_258_600), vector["battery_pct"], ts(1_797_258_660))

      expected_alert =
        case vector["expected_backend_alert"] do
          "low_battery" -> :low_battery
          "critical_battery" -> :critical_battery
          nil -> nil
          other -> flunk("unknown alert " <> other)
        end

      assert decision == {:advance, next, expected_alert}, context
      assert alert_name(decision) == vector["expected_backend_alert"], context
    end
  end

  test "battery_tiers.json sequences" do
    cases = load("battery_tiers.json")["sequences"]
    assert length(cases) >= 3

    for vector <- cases do
      {_, _, tiers, alerts} =
        Enum.reduce(vector["readings"], {tier(vector["start_tier"]), 0, [], []}, fn pct,
                                                                                    {prior, index,
                                                                                     tiers,
                                                                                     alerts} ->
          decision =
            Battery.decide(
              prior,
              ts(1_797_258_600 + index * 60),
              pct,
              ts(1_797_258_600 + (index + 1) * 60)
            )

          {:advance, next, _alert} = decision

          alerts =
            case alert_name(decision) do
              nil -> alerts
              name -> [{index, name} | alerts]
            end

          {next, index + 1, [Battery.tier_to_string(next) | tiers], alerts}
        end)

      assert Enum.reverse(tiers) == vector["expected_tiers"], vector["name"]

      expected_alerts =
        for %{"index" => index, "alert" => alert} <- vector["expected_backend_alerts"],
            do: {index, alert}

      assert Enum.reverse(alerts) == expected_alerts, vector["name"]
    end
  end

  test "battery_tiers.json backend_decisions" do
    cases = load("battery_tiers.json")["backend_decisions"]
    assert cases != []

    for vector <- cases do
      prior_updated_at = vector["prior_updated_at_unix"] && ts(vector["prior_updated_at_unix"])

      decision =
        Battery.decide(
          tier(vector["prior_tier"]),
          prior_updated_at,
          vector["battery_pct"],
          ts(vector["recorded_at_unix"])
        )

      actual =
        case decision do
          :keep -> {"keep", nil}
          {:advance, next, _alert} -> {"advance", Battery.tier_to_string(next)}
        end

      assert actual == {vector["expected"], vector["expected_tier"]}, vector["name"]
      assert alert_name(decision) == vector["expected_alert"], vector["name"]
    end
  end

  # Entries about the firmware's side ---------------------------------------------
  # Checked here as far as the backend can observe them, so that every entry of
  # every vector file is visited by this suite.

  test "device_config.json fields are exactly what DeviceConfig.to_json/1 emits, in order" do
    vectors = load("device_config.json")

    for device_id <- [
          "0f8fad5b-d9cb-469f-a165-70867728950e",
          vectors["defaults"]["firmware_default_device_id"]
        ] do
      encoded = device_id |> DeviceConfig.default() |> DeviceConfig.to_json() |> Jason.encode!()
      %Jason.OrderedObject{values: pairs} = Jason.decode!(encoded, objects: :ordered_objects)
      assert Enum.map(pairs, &elem(&1, 0)) == vectors["fields"]
    end
  end

  test "battery_tiers.json tiers and charging_transitions" do
    vectors = load("battery_tiers.json")
    assert vectors["tiers"] == Enum.map([:normal, :low, :critical], &Battery.tier_to_string/1)

    # Charging is a collar-only input: the wire carries no charging flag, so
    # the backend's tiers only ever see the on-battery transitions above.
    # Every charging transition keeps the collar at full power.
    assert vectors["charging_transitions"] != []

    for vector <- vectors["charging_transitions"] do
      assert vector["charging"] == true
      assert {:ok, _} = Battery.tier_from_string(vector["from"])
      assert vector["expected_tier"] == "normal"
    end
  end

  test "telemetry constants: the firmware's batches fit the backend's limits" do
    single = load("telemetry_single.json")["constants"]
    batch = load("telemetry_batch.json")["constants"]

    assert batch["firmware_guaranteed_batch_fixes"] <= batch["firmware_max_batch_fixes"]
    assert batch["firmware_max_batch_fixes"] <= TelemetryBatch.max_points()
    assert batch["firmware_safe_batch_body_bytes"] == single["safe_batch_body_bytes"]
    assert batch["firmware_safe_batch_body_bytes"] <= JsonBody.max_body_bytes()
    assert batch["firmware_min_point_json_len"] <= batch["firmware_max_point_json_len"]

    # The widest cell always leaves room for the widest point.
    assert batch["firmware_batch_envelope_len"] + batch["firmware_max_point_json_len"] +
             byte_size(~s(,"cell":)) + batch["firmware_max_cell_json_len"] <=
             batch["firmware_safe_batch_body_bytes"]
  end

  test "upload_responses.json outcomes, firmware_errors and the firmware-only invalid responses" do
    vectors = load("upload_responses.json")

    assert MapSet.new(vectors["outcomes"]) ==
             status_cases() |> Enum.map(&elem(&1, 1)) |> MapSet.new()

    errors = MapSet.new(vectors["firmware_errors"])

    for vector <- vectors["invalid_config_responses"] do
      assert vector["expected_firmware_error"] in errors, vector["name"]
    end

    firmware_only =
      Enum.reject(vectors["invalid_config_responses"], & &1["backend_rejects_config"])

    assert firmware_only != []

    # What the backend can observe of the responses only the collar's parser
    # rejects: none of them is something this backend could emit.
    for vector <- firmware_only do
      name = vector["name"]
      raw = vector["response_json"]

      case {vector["expected_firmware_error"], Jason.decode(raw)} do
        {error, {:error, _}} when error in ["truncated", "malformed"] ->
          :ok

        {"not_found", {:ok, response}} ->
          refute Map.has_key?(response, "config"), name

        {"wrong_type", {:ok, %{"config" => config}}} ->
          refute is_map(config), name
          assert {:error, _} = DeviceConfig.decode(config), name

        {"duplicate_key", {:ok, %{"config" => config}}} ->
          # Jason never writes a key twice; the collar refuses such a body
          # rather than guess.
          assert is_map(config), name
          keys = Regex.scan(~r/"([a-z_]+)":/, raw, capture: :all_but_first)
          assert length(keys) > length(Enum.uniq(keys)), name

        other ->
          flunk("#{name}: unexpected #{inspect(other)}")
      end
    end
  end

  # status_outcomes.json --------------------------------------------------------

  defp request(body), do: Plug.Test.conn(:post, "/api/v1/telemetry", body)

  defp json_request(body),
    do: body |> request() |> Plug.Conn.put_req_header("content-type", "application/json")

  defp through_require_json(conn, opts \\ []) do
    case JsonBody.read(conn, &Telemetry.decode_request/1, opts) do
      {:ok, conn, _payload} -> Plug.Conn.send_resp(conn, 200, "")
      {:halt, conn} -> conn
    end
  end

  # The response the backend produces for each documented ingestion result.
  defp backend_response(result_name) do
    valid_body = ~s({"device_id":"#{@telemetry_device}","latitude":0,"longitude":0})
    conn = request("")

    case result_name do
      "stored" ->
        Responses.json(conn, 201, %{})

      "duplicate" ->
        Responses.conflict(conn, "already received")

      "bad_request" ->
        through_require_json(json_request(~s({"device_id":)))

      "body_too_large" ->
        through_require_json(json_request(valid_body), max_body_bytes: 16)

      "unsupported_media_type" ->
        through_require_json(request(valid_body))

      "missing_token" ->
        TelemetryController.ingest_error_response(conn, :missing_token)

      "invalid_token" ->
        TelemetryController.ingest_error_response(conn, :invalid_token)

      "unknown_device" ->
        TelemetryController.ingest_error_response(conn, :unknown_device)

      "rate_limited" ->
        Responses.too_many_requests(conn, 30)

      "internal_error" ->
        error = %DBConnection.ConnectionError{message: "connection not available"}

        {conn, log} =
          with_log(fn ->
            TelemetryController.ingest_error_response(conn, {:database, {:query_failed, error}})
          end)

        assert log =~ "Database query failed: "
        conn

      other ->
        flunk("no backend path for " <> other)
    end
  end

  test "status_outcomes.json backend_ingestion_statuses" do
    statuses = status_cases()
    entries = load("status_outcomes.json")["backend_ingestion_statuses"]
    assert length(entries) == 10

    for entry <- entries do
      name = entry["backend_result"]
      status = entry["http_status"]
      outcome = entry["expected_outcome"]
      # Every status the backend emits is a row of the classification table.
      assert Enum.any?(statuses, fn {row_status, row_outcome, _} ->
               row_status == status and row_outcome == outcome
             end),
             name

      # And the backend really emits it.
      assert backend_response(name).status == status, name
    end

    # A missing token is a Bearer challenge.
    assert Plug.Conn.get_resp_header(backend_response("missing_token"), "www-authenticate") ==
             ["Bearer"]
  end

  test "status_outcomes.json cases form a complete table" do
    statuses = status_cases()

    assert statuses |> Enum.map(&elem(&1, 1)) |> MapSet.new() ==
             MapSet.new(~w(accepted duplicate_accepted malformed_rejected
                           auth_or_device_rejected transient_failure))

    # Exactly the two acknowledging outcomes pop the collar's queue.
    for {status, outcome, is_ack} <- statuses do
      assert is_ack == outcome in ["accepted", "duplicate_accepted"], inspect(status)
    end
  end
end
