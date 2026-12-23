defmodule InternetOfDogs.Domain.CellObservationTest do
  @moduledoc """
  Tests for `InternetOfDogs.Domain.CellObservation`: decoding, bounds and
  the JSON of the private reads. Every cell identity here is synthetic. The
  shared vectors are checked in `InternetOfDogs.ProtocolVectorsTest`.
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.{CellObservation, Decode, Time}

  @device_id "0f8fad5b-d9cb-469f-a165-70867728950e"
  @row_id "7c9e6679-7425-40de-944b-e07fc1f90ae7"

  defp body(extra \\ %{}) do
    Map.merge(
      %{"rat" => "lte_cat_m", "mcc" => 722, "mnc" => 7, "tac" => 12_345, "cell_id" => 1_000_001},
      extra
    )
  end

  defp neighbor(extra \\ %{}), do: Map.merge(%{"earfcn" => 9260, "pci" => 70}, extra)

  defp decode!(body) do
    assert {:ok, request} = CellObservation.decode(body)
    request
  end

  defp decode_error(body) do
    assert {:error, error} = CellObservation.decode(body)
    Decode.describe(error)
  end

  defp validate(body), do: body |> decode!() |> CellObservation.validate()

  test "decode a minimal cell" do
    minimal = %{
      rat: "lte_cat_m",
      mcc: 722,
      mnc: 7,
      tac: 12_345,
      cell_id: 1_000_001,
      pci: nil,
      earfcn: nil,
      rsrp: nil,
      rsrq: nil,
      rssi: nil,
      sinr: nil,
      neighbors: []
    }

    assert decode!(body()) === minimal

    nulls = Map.new(~w(pci earfcn rsrp rsrq rssi sinr neighbors), &{&1, nil})
    assert decode!(body(nulls)) === minimal
    assert decode!(body(%{"neighbors" => []})) === minimal
    # Unknown keys are ignored, as everywhere in the protocol.
    assert decode!(body(%{"tx_power" => 255})) === minimal
  end

  test "decode a full cell with neighbors" do
    signal = %{"rsrp" => -103, "rsrq" => -20, "rssi" => -67, "sinr" => -11}

    decoded =
      signal
      |> Map.merge(%{
        "pci" => 69,
        "earfcn" => 9260,
        "neighbors" => [neighbor(signal), neighbor()]
      })
      |> body()
      |> decode!()

    assert %{pci: 69, earfcn: 9260, rsrp: -103, rsrq: -20, rssi: -67, sinr: -11} = decoded

    assert decoded.neighbors === [
             %{earfcn: 9260, pci: 70, rsrp: -103, rsrq: -20, rssi: -67, sinr: -11},
             %{earfcn: 9260, pci: 70, rsrp: nil, rsrq: nil, rssi: nil, sinr: nil}
           ]

    assert CellObservation.validate(decoded) === {:ok, decoded}
  end

  test "decode errors name the field" do
    for field <- ~w(rat mcc mnc tac cell_id) do
      assert decode_error(Map.delete(body(), field)) == "Missing required field: " <> field
      assert decode_error(body(%{field => nil})) =~ "Invalid field #{field}: expected "
    end

    assert decode_error(body(%{"mcc" => 722.0})) ==
             "Invalid field mcc: expected integer, got number"

    assert decode_error(body(%{"tac" => "0x1234"})) ==
             "Invalid field tac: expected integer, got string"

    assert decode_error(body(%{"neighbors" => %{}})) ==
             "Invalid field neighbors: expected array, got object"

    assert decode_error(body(%{"neighbors" => [neighbor(), %{"pci" => 1}]})) ==
             "Missing required field: neighbors.1.earfcn"

    assert decode_error(body(%{"neighbors" => [%{"earfcn" => 1}]})) ==
             "Missing required field: neighbors.0.pci"

    assert decode_error(body(%{"neighbors" => [neighbor(%{"rsrp" => -90.5})]})) ==
             "Invalid field neighbors.0.rsrp: expected integer, got number"

    for value <- [[], "x", 3, true] do
      assert {:error, {"Dict", _found, []}} = CellObservation.decode(value)
    end
  end

  test "every rat is accepted, and nothing else" do
    assert CellObservation.rats() == ~w(lte_cat_m nb_iot lte gsm)
    for rat <- CellObservation.rats(), do: assert({:ok, _} = validate(body(%{"rat" => rat})))

    for rat <- ["", "LTE", "lte ", "5g", "lte_cat_m\n"] do
      assert validate(body(%{"rat" => rat})) ==
               {:error, "rat must be one of: lte_cat_m, nb_iot, lte, gsm"}
    end
  end

  test "every bound is inclusive" do
    assert Keyword.keys(CellObservation.bounds()) ==
             ~w(mcc mnc tac cell_id pci earfcn rsrp rsrq rssi sinr)a

    for {field, {min, max}} <- CellObservation.bounds() do
      name = Atom.to_string(field)
      for value <- [min, max], do: assert({:ok, _} = validate(body(%{name => value})))

      for value <- [min - 1, max + 1] do
        message = "#{name} must be between #{min} and #{max}"
        assert validate(body(%{name => value})) == {:error, message}

        # A neighbor has the same bounds, without the identity.
        if field not in ~w(mcc mnc tac cell_id)a do
          assert validate(body(%{"neighbors" => [neighbor(), neighbor(%{name => value})]})) ==
                   {:error, "neighbors[1]: " <> message}
        end
      end
    end
  end

  test "at most six neighbors" do
    assert CellObservation.max_neighbors() == 6
    with_neighbors = &body(%{"neighbors" => List.duplicate(neighbor(), &1)})
    assert {:ok, %{neighbors: [_, _, _, _, _, _]}} = validate(with_neighbors.(6))

    assert validate(with_neighbors.(7)) ==
             {:error, "neighbors must contain at most 6 items"}
  end

  test "validate_optional names the cell" do
    assert CellObservation.validate_optional(nil) == {:ok, nil}
    request = decode!(body())
    assert CellObservation.validate_optional(request) == {:ok, request}

    assert CellObservation.validate_optional(%{request | mnc: -1}) ==
             {:error, "cell: mnc must be between 0 and 999"}
  end

  test "to json" do
    observed_at = Time.from_unix_seconds(1_767_225_600)

    stored =
      body(%{"pci" => 69, "rsrp" => -103, "neighbors" => [neighbor(%{"sinr" => -3})]})
      |> decode!()
      |> Map.merge(%{
        id: @row_id,
        device_id: @device_id,
        observed_at: observed_at,
        received_at: observed_at + 2 * 1_000_000_000
      })

    # The exact bytes, pinning the field order.
    observation =
      ~s({"id":"#{@row_id}","device_id":"#{@device_id}",) <>
        ~s("observed_at":"2026-01-01T00:00:00Z","received_at":"2026-01-01T00:00:02Z",) <>
        ~s("rat":"lte_cat_m","mcc":722,"mnc":7,"tac":12345,"cell_id":1000001,"pci":69,) <>
        ~s("earfcn":null,"rsrp":-103,"rsrq":null,"rssi":null,"sinr":null,) <>
        ~s("neighbors":[{"earfcn":9260,"pci":70,"rsrp":null,"rsrq":null,"rssi":null,"sinr":-3}]})

    assert Jason.encode!(CellObservation.to_json(stored)) == observation

    assert Jason.encode!(CellObservation.list_to_json(@device_id, [stored])) ==
             ~s({"device_id":"#{@device_id}","count":1,"observations":[#{observation}]})

    assert Jason.encode!(CellObservation.list_to_json(@device_id, [])) ==
             ~s({"device_id":"#{@device_id}","count":0,"observations":[]})
  end
end
