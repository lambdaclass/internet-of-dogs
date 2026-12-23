defmodule InternetOfDogs.Domain.UuidTest do
  @moduledoc """
  Ported from the original Gleam backend's tests.

  The Elixir `Uuid.t()` is the canonical string itself, so Gleam's
  `uuid.to_string(id)` is `id`, and `uuid.to_json(id)` is the string encoded
  as JSON. Gleam's `uuid.decoder()` only decodes database rows, which Ecto
  handles in the Elixir port; its JSON uses are replaced by `Uuid.parse/1` on
  the decoded string.
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.Uuid

  test "parse valid lowercase" do
    assert {:ok, id} = Uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
    assert id == "0f8fad5b-d9cb-469f-a165-70867728950e"
  end

  test "parse normalises uppercase" do
    assert {:ok, id} = Uuid.parse("0F8FAD5B-D9CB-469F-A165-70867728950E")
    assert id == "0f8fad5b-d9cb-469f-a165-70867728950e"
  end

  test "parse rejects malformed input" do
    assert Uuid.parse("") == :error
    assert Uuid.parse("not-a-uuid") == :error
    # Missing hyphens.
    assert Uuid.parse("0f8fad5bd9cb469fa16570867728950e") == :error
    # Non-hex character.
    assert Uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950g") == :error
    # Wrong group lengths.
    assert Uuid.parse("0f8fad5-bd9cb-469f-a165-70867728950e") == :error
    # Too long.
    assert Uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e0") == :error
    # Surrounding whitespace is not trimmed.
    assert Uuid.parse(" 0f8fad5b-d9cb-469f-a165-70867728950e") == :error
    # Braced / URN forms are not accepted.
    assert Uuid.parse("{0f8fad5b-d9cb-469f-a165-70867728950e}") == :error
    # Bytes that are not UTF-8, as a path segment can carry them.
    assert Uuid.parse(<<0xFF>>) == :error
    assert Uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950" <> <<0xE2>>) == :error
  end

  test "json round trip" do
    assert {:ok, id} = Uuid.parse("0f8fad5b-d9cb-469f-a165-70867728950e")
    encoded = Jason.encode!(id)
    assert encoded == "\"0f8fad5b-d9cb-469f-a165-70867728950e\""
    # Gleam: `json.parse(encoded, uuid.decoder()) == Ok(id)`.
    assert encoded |> Jason.decode!() |> Uuid.parse() == {:ok, id}
  end

  test "decoder rejects invalid uuid" do
    # Gleam asserts the decode error's `expected` is "UUID"; with no Elixir
    # `uuid.decoder()` counterpart, only the rejection itself is checked.
    assert "\"nope\"" |> Jason.decode!() |> Uuid.parse() == :error
  end

  # Parity additions (not in the Gleam suite) ----------------------------------------

  # Gleam splits on "-", requires group lengths [8, 4, 4, 4, 12] and checks
  # every grapheme against "0123456789abcdef" after `string.lowercase`.
  test "parity: other malformed inputs" do
    for input <- [
          "0f8fad5b-d9cb-469f-a165-70867728950e ",
          "0f8fad5b-d9cb-469f-a165-70867728950e\n",
          "urn:uuid:0f8fad5b-d9cb-469f-a165-70867728950e",
          "0f8fad5b-d9cb-469f-a165-70867728950e-",
          "0f8fad5b--d9cb-469f-a165-70867728950e",
          "0f8fad5b-d9cb-469f-a165-7086772895",
          "0f8fad5b-d9cb-469f-a165_70867728950e",
          "0f8fad5b-d9cb-469f-a165-70867728950é",
          "0f8fad5b-d9cb-469f-a165-7086772895０e",
          "-0f8fad5b-d9cb-469f-a165-70867728950e",
          "----"
        ] do
      assert Uuid.parse(input) == :error, "accepted #{inspect(input)}"
    end
  end

  test "parity: mixed case and the nil uuid" do
    assert Uuid.parse("0f8FAD5b-D9cb-469F-a165-70867728950E") ==
             {:ok, "0f8fad5b-d9cb-469f-a165-70867728950e"}

    assert Uuid.parse("00000000-0000-0000-0000-000000000000") ==
             {:ok, "00000000-0000-0000-0000-000000000000"}

    assert Uuid.parse("FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF") ==
             {:ok, "ffffffff-ffff-ffff-ffff-ffffffffffff"}
  end
end
