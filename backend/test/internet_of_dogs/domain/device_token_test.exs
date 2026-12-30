defmodule InternetOfDogs.Domain.DeviceTokenTest do
  @moduledoc "Tests for `InternetOfDogs.Domain.DeviceToken`."

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.DeviceToken

  defp lowercase_hex?(value) do
    value
    |> String.graphemes()
    |> Enum.all?(&String.contains?("0123456789abcdef", &1))
  end

  test "generate format" do
    token = DeviceToken.generate()
    assert String.starts_with?(token, "ptk_")
    assert String.length(token) == 4 + 64
    assert lowercase_hex?(String.slice(token, 4..-1//1))
  end

  test "generate is random" do
    tokens = Enum.map(1..20, fn _ -> DeviceToken.generate() end)
    assert length(Enum.uniq(tokens)) == 20
  end

  test "hash is lowercase sha256 hex" do
    assert DeviceToken.hash("abc") ==
             "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"

    hashed = DeviceToken.hash(DeviceToken.generate())
    assert String.length(hashed) == 64
    assert lowercase_hex?(hashed)
  end

  test "a device without a stored token never authorizes an upload" do
    # There is nothing to compare with, so no token helps either.
    for provided <- [nil, "", "anything", DeviceToken.generate()] do
      assert DeviceToken.authorize(nil, provided) == :missing_token, inspect(provided)
    end
  end

  test "authorize" do
    token = DeviceToken.generate()
    expected = DeviceToken.hash(token)
    assert DeviceToken.authorize(expected, token) == :authorized
    assert DeviceToken.authorize(expected, nil) == :missing_token
    assert DeviceToken.authorize(expected, DeviceToken.generate()) == :invalid_token
    # Tokens are compared exactly: no case folding, no prefix matching.
    assert DeviceToken.authorize(expected, String.upcase(token)) == :invalid_token
    assert DeviceToken.authorize(expected, String.slice(token, 0..-2//1)) == :invalid_token
  end

  test "malformed stored hash never matches" do
    assert DeviceToken.authorize("not-hex", "ptk_x") == :invalid_token
    assert DeviceToken.authorize("", "") == :invalid_token
  end

  test "from_headers bearer" do
    assert DeviceToken.from_headers([{"authorization", "Bearer ptk_abc"}]) == "ptk_abc"
    # The scheme is case-insensitive and the token is trimmed.
    assert DeviceToken.from_headers([{"authorization", "bearer   ptk_abc  "}]) == "ptk_abc"
    assert DeviceToken.from_headers([{"authorization", "BEARER ptk_abc"}]) == "ptk_abc"
    assert DeviceToken.from_headers([{"authorization", "  Bearer ptk_abc"}]) == "ptk_abc"
  end

  test "from_headers x-device-token" do
    assert DeviceToken.from_headers([{"x-device-token", " ptk_abc "}]) == "ptk_abc"
    # Other authorization schemes fall back to X-Device-Token.
    assert DeviceToken.from_headers([
             {"authorization", "Basic dXNlcjpwYXNz"},
             {"x-device-token", "ptk_abc"}
           ]) == "ptk_abc"

    # An empty bearer token falls back too.
    assert DeviceToken.from_headers([
             {"authorization", "Bearer   "},
             {"x-device-token", "ptk_abc"}
           ]) == "ptk_abc"
  end

  test "from_headers bearer takes precedence" do
    assert DeviceToken.from_headers([
             {"x-device-token", "ptk_header"},
             {"authorization", "Bearer ptk_bearer"}
           ]) == "ptk_bearer"
  end

  test "from_headers missing or blank" do
    assert DeviceToken.from_headers([]) == nil
    assert DeviceToken.from_headers([{"content-type", "application/json"}]) == nil
    assert DeviceToken.from_headers([{"x-device-token", "   "}]) == nil
    assert DeviceToken.from_headers([{"authorization", "Bearer"}]) == nil
    assert DeviceToken.from_headers([{"authorization", "Token ptk_abc"}]) == nil
  end

  test "from_headers never raises on bytes that are not UTF-8" do
    # Header values are raw bytes that anyone can send. Such a token is a
    # token like any other: it just never matches a stored digest.
    for junk <- [<<0xFF>>, <<0xE2>>, <<0xCC, 0x81, 0xFF>>, <<0xF0, 0x9F>>] do
      assert DeviceToken.from_headers([{"authorization", junk}]) == nil
      assert DeviceToken.from_headers([{"authorization", "Bearer " <> junk}]) == junk
      assert DeviceToken.from_headers([{"x-device-token", " " <> junk <> " "}]) == junk
      assert DeviceToken.authorize(DeviceToken.hash("ptk_abc"), junk) == :invalid_token
    end
  end
end
