defmodule PetTracker.Domain.SharingTest do
  @moduledoc "A port of the Gleam backend's `test/pet_tracker/domain/sharing_test.gleam`."

  use ExUnit.Case, async: true

  alias PetTracker.Domain.Sharing

  # `json.parse(body, sharing.patch_decoder())`, then `sharing.validate_patch`;
  # any decoding failure becomes `"decode error"`.
  defp parse(body) do
    case body |> Jason.decode!() |> Sharing.decode_patch() do
      {:ok, request} -> Sharing.validate_patch(request)
      {:error, _} -> {:error, "decode error"}
    end
  end

  test "visibility strings" do
    assert Sharing.visibility_to_string(:community) === "community"
    assert Sharing.visibility_to_string(:private) === "private"
    assert Sharing.visibility_to_string(:lost_only) === "lost_only"
    assert Sharing.visibility_from_string("lost_only") === {:ok, :lost_only}

    assert Sharing.visibility_from_string("public") ===
             {:error, "map_visibility must be one of: community, private, lost_only"}
  end

  test "patch accepts any non empty subset" do
    assert parse(~s({"map_visibility":"private"})) ===
             {:ok, %{map_visibility: :private, approximate_location: nil}}

    assert parse(~s({"approximate_location":false})) ===
             {:ok, %{map_visibility: nil, approximate_location: false}}

    assert parse(~s({"map_visibility":"lost_only","approximate_location":true})) ===
             {:ok, %{map_visibility: :lost_only, approximate_location: true}}
  end

  test "patch rejects invalid bodies" do
    assert parse("{}") ===
             {:error,
              "Request body must include at least one of: map_visibility, approximate_location"}

    assert parse(~s({"map_visibility":"private","colour":"red"})) ===
             {:error, "Unknown field: colour (allowed: map_visibility, approximate_location)"}

    assert parse(~s({"map_visibility":"public"})) ===
             {:error, "map_visibility must be one of: community, private, lost_only"}

    # null and wrong types fail decoding.
    assert parse(~s({"map_visibility":null})) === {:error, "decode error"}
    assert parse(~s({"approximate_location":"yes"})) === {:error, "decode error"}
    assert parse(~s({"approximate_location":1})) === {:error, "decode error"}
    assert parse("[]") === {:error, "decode error"}
  end
end
