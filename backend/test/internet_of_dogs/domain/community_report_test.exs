defmodule InternetOfDogs.Domain.CommunityReportTest do
  @moduledoc "Tests for `InternetOfDogs.Domain.CommunityReport`."

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.{CommunityReport, Decode, Time}

  @reporter "0f8fad5b-d9cb-469f-a165-70867728950e"
  @other "7c9e6679-7425-40de-944b-e07fc1f90ae7"

  @body %{
    "kind" => "lost",
    "pet_name" => "Toby",
    "description" => "Brown, medium sized, red scarf",
    "contact_note" => "Call 11 5555 0000",
    "latitude" => -34.6037,
    "longitude" => -58.3816,
    "ttl_hours" => 48
  }

  # The body as the API reads it: through JSON, decoded, then validated. A
  # decoding failure becomes its message.
  defp parse(body) do
    case body |> Jason.encode!() |> Jason.decode!() |> CommunityReport.decode_request() do
      {:ok, request} -> CommunityReport.validate(request)
      {:error, error} -> {:error, Decode.describe(error)}
    end
  end

  defp parse_with(fields), do: parse(Map.merge(@body, fields))

  defp report(fields) do
    Map.merge(
      %{
        id: "3f2b8f6e-1c1a-4c3e-9a7e-0c9b1f2d4e5a",
        reporter_id: @reporter,
        reporter_handle: "Ana B.",
        kind: :found,
        pet_name: nil,
        description: "Small and white",
        contact_note: nil,
        latitude: -34.6,
        longitude: -58.4,
        status: :open,
        expires_at: Time.from_unix_seconds(1_767_225_600 + 7 * 86_400),
        created_at: Time.from_unix_seconds(1_767_225_600),
        resolved_at: nil
      },
      fields
    )
  end

  defp json(report, viewer_id),
    do: report |> CommunityReport.to_json(viewer_id) |> Jason.encode!()

  # Requests ------------------------------------------------------------------

  test "a complete request" do
    assert parse(@body) ===
             {:ok,
              %{
                kind: :lost,
                pet_name: "Toby",
                description: "Brown, medium sized, red scarf",
                contact_note: "Call 11 5555 0000",
                latitude: -34.6037,
                longitude: -58.3816,
                ttl_hours: 48
              }}
  end

  test "only kind, description and the place are required" do
    required = Map.take(@body, ["kind", "description", "latitude", "longitude"])

    assert {:ok, %{pet_name: nil, contact_note: nil, ttl_hours: 168}} = parse(required)

    for field <- Map.keys(required) do
      assert parse(Map.delete(required, field)) ===
               {:error, "Missing required field: " <> field}
    end

    assert {:ok, %{pet_name: nil, contact_note: nil}} =
             parse_with(%{"pet_name" => nil, "contact_note" => nil})
  end

  test "the caller cannot name another reporter" do
    assert parse_with(%{"reporter_id" => @other, "status" => "resolved"}) === parse(@body)
  end

  test "kind" do
    assert {:ok, %{kind: :found}} = parse_with(%{"kind" => "found"})

    for kind <- ["stolen", "Lost", ""] do
      assert parse_with(%{"kind" => kind}) === {:error, "kind must be one of: lost, found"}
    end
  end

  test "texts are trimmed, and blank optional ones are absent" do
    assert {:ok, %{pet_name: "Toby", description: "Brown", contact_note: nil}} =
             parse_with(%{
               "pet_name" => "  Toby\n",
               "description" => "\t Brown ",
               "contact_note" => " \n "
             })

    assert {:ok, %{pet_name: nil}} = parse_with(%{"pet_name" => ""})
  end

  test "description is required, up to 500 code points" do
    for blank <- ["", "  \n\t"] do
      assert parse_with(%{"description" => blank}) ===
               {:error, "description must not be empty"}
    end

    longest = String.duplicate("ñ", 500)
    assert {:ok, %{description: ^longest}} = parse_with(%{"description" => longest <> "  "})

    assert parse_with(%{"description" => longest <> "x"}) ===
             {:error, "description must be at most 500 characters long"}
  end

  test "lengths count code points, like the check of the table" do
    # One grapheme of five code points: 100 of them fit exactly, 101 do not.
    family = "👨‍👩‍👧"
    assert length(String.to_charlist(family)) == 5
    assert {:ok, _} = parse_with(%{"description" => String.duplicate(family, 100)})

    assert parse_with(%{"description" => String.duplicate(family, 101)}) ===
             {:error, "description must be at most 500 characters long"}
  end

  test "pet_name has at most 80 characters, contact_note 160" do
    for {field, max} <- [{"pet_name", 80}, {"contact_note", 160}] do
      assert {:ok, _} = parse_with(%{field => String.duplicate("a", max)})

      assert parse_with(%{field => String.duplicate("a", max + 1)}) ===
               {:error, "#{field} must be at most #{max} characters long"}
    end
  end

  test "null characters, which PostgreSQL cannot store, are refused" do
    for field <- ["pet_name", "description", "contact_note"] do
      assert parse_with(%{field => "a" <> <<0>> <> "b"}) ===
               {:error, field <> " must not contain null characters"}
    end
  end

  test "coordinates" do
    assert {:ok, %{latitude: 90.0, longitude: -180.0}} =
             parse_with(%{"latitude" => 90, "longitude" => -180})

    assert parse_with(%{"latitude" => 90.1}) ===
             {:error, "latitude must be between -90.0 and 90.0"}

    assert parse_with(%{"longitude" => -180.1}) ===
             {:error, "longitude must be between -180.0 and 180.0"}
  end

  test "ttl_hours is 1 to 336" do
    assert {:ok, %{ttl_hours: 1}} = parse_with(%{"ttl_hours" => 1})
    assert {:ok, %{ttl_hours: 336}} = parse_with(%{"ttl_hours" => 336})

    for hours <- [0, -1, 337] do
      assert parse_with(%{"ttl_hours" => hours}) ===
               {:error, "ttl_hours must be between 1 and 336"}
    end
  end

  test "wrong types" do
    for {field, value, message} <- [
          {"kind", 1, "Invalid field kind: expected string, got integer"},
          {"pet_name", 1, "Invalid field pet_name: expected string, got integer"},
          {"description", nil, "Invalid field description: expected string, got null"},
          {"latitude", "1", "Invalid field latitude: expected number, got string"},
          {"ttl_hours", nil, "Invalid field ttl_hours: expected integer, got null"},
          {"ttl_hours", 1.5, "Invalid field ttl_hours: expected integer, got number"}
        ] do
      assert parse_with(%{field => value}) === {:error, message}
    end

    assert parse([]) === {:error, "Request body must be a JSON object"}
  end

  # JSON ----------------------------------------------------------------------

  test "JSON of the reporter's own report, keys in order" do
    assert json(report(%{}), @reporter) ===
             ~s({"id":"3f2b8f6e-1c1a-4c3e-9a7e-0c9b1f2d4e5a","kind":"found",) <>
               ~s("pet_name":null,"description":"Small and white","contact_note":null,) <>
               ~s("latitude":-34.6,"longitude":-58.4,"status":"open",) <>
               ~s("reporter_handle":"Ana B.","is_mine":true,) <>
               ~s("expires_at":"2026-01-08T00:00:00Z","created_at":"2026-01-01T00:00:00Z",) <>
               ~s("resolved_at":null})
  end

  test "JSON for others says nothing about the reporter but the handle" do
    # Whatever else a row might carry.
    stored = report(%{reporter_handle: nil}) |> Map.put(:email, "ana@example.com")
    encoded = json(stored, @other)
    decoded = Jason.decode!(encoded)

    assert decoded["is_mine"] === false
    assert decoded["reporter_handle"] === nil
    refute encoded =~ @reporter
    refute encoded =~ "ana@example.com"
    refute Map.has_key?(decoded, "reporter_id")
  end

  test "JSON of a resolved report" do
    resolved = report(%{status: :resolved, resolved_at: Time.from_unix_seconds(1_767_229_200)})

    assert %{"status" => "resolved", "resolved_at" => "2026-01-01T01:00:00Z"} =
             resolved |> json(@reporter) |> Jason.decode!()
  end

  test "stored values round-trip" do
    for kind <- [:lost, :found] do
      assert kind |> CommunityReport.kind_to_string() |> CommunityReport.kind_from_string() ===
               {:ok, kind}
    end

    for status <- [:open, :resolved] do
      assert status
             |> CommunityReport.status_to_string()
             |> CommunityReport.status_from_string() === {:ok, status}
    end

    assert {:error, _} = CommunityReport.status_from_string("closed")
  end
end
