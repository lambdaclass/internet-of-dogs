defmodule InternetOfDogs.Domain.SessionTokenTest do
  @moduledoc """
  Ported from the original Gleam backend's tests.

  Gleam's `==` compiles to `=:=` and its `!=` to `/=`, so `==` assertions are
  ported as `===` and `!=` assertions as `!==`. `Some(Credential(token,
  BearerHeader))` is `{token, :bearer}`, `SessionCookie` is `:cookie` and
  `None` is `nil`.

  Added: `repeated headers`, the `parse_cookies` tests, and the tests of
  header values that are not UTF-8: headers are raw bytes that anyone can
  send, so nothing here may raise on them.
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.SessionToken

  defp token(digit), do: "pts_" <> String.duplicate(digit, 64)

  test "generate" do
    first = SessionToken.generate()
    assert String.starts_with?(first, "pts_")
    assert String.length(first) === 68
    assert SessionToken.well_formed?(first)
    assert first !== SessionToken.generate()
  end

  test "hash is lowercase sha256 hex" do
    # printf 'pts_' | sha256sum
    assert SessionToken.hash("pts_") ===
             "b934cafe4d6e383a9479c64cf9f684b43cf9ff763d1e077af6c8aca325823222"

    hashed = SessionToken.hash(token("a"))
    assert String.length(hashed) === 64
    assert :string.lowercase(hashed) === hashed
    assert hashed === SessionToken.hash(token("a"))
    assert hashed !== SessionToken.hash(token("b"))
  end

  test "is well formed" do
    assert SessionToken.well_formed?(token("0"))
    assert SessionToken.well_formed?("pts_" <> String.duplicate("0123456789abcdef", 4))
    # Collar tokens, other prefixes, wrong lengths and uppercase are rejected.
    refute SessionToken.well_formed?("ptk_" <> String.duplicate("a", 64))
    refute SessionToken.well_formed?("PTS_" <> String.duplicate("a", 64))
    refute SessionToken.well_formed?("pts_" <> String.duplicate("a", 63))
    refute SessionToken.well_formed?("pts_" <> String.duplicate("a", 65))
    refute SessionToken.well_formed?("pts_" <> String.duplicate("A", 64))
    refute SessionToken.well_formed?("pts_" <> String.duplicate("g", 64))
    refute SessionToken.well_formed?("")
  end

  test "bearer header" do
    assert SessionToken.from_headers([{"authorization", "Bearer " <> token("a")}]) ===
             {token("a"), :bearer}

    # The scheme is case-insensitive and the token is trimmed.
    assert SessionToken.from_headers([{"authorization", "  bEaReR   " <> token("b") <> "  "}]) ===
             {token("b"), :bearer}
  end

  test "collar tokens never authenticate owners" do
    collar = "ptk_" <> String.duplicate("a", 64)
    assert SessionToken.from_headers([{"authorization", "Bearer " <> collar}]) === nil
    assert SessionToken.from_headers([{"cookie", "pt_session=" <> collar}]) === nil
    assert SessionToken.from_headers([{"x-device-token", token("a")}]) === nil
  end

  test "cookie fallback" do
    assert SessionToken.from_headers([
             {"cookie", "theme=dark; pt_session=" <> token("c") <> "; other=1"}
           ]) === {token("c"), :cookie}

    # A malformed or foreign bearer token falls back to the cookie.
    assert SessionToken.from_headers([
             {"authorization", "Bearer ptk_nope"},
             {"cookie", "pt_session=" <> token("d")}
           ]) === {token("d"), :cookie}

    # Other schemes are ignored.
    assert SessionToken.from_headers([{"authorization", "Basic " <> token("e")}]) === nil
    assert SessionToken.from_headers([{"cookie", "session=" <> token("e")}]) === nil
  end

  test "bearer takes precedence over the cookie" do
    assert SessionToken.from_headers([
             {"cookie", "pt_session=" <> token("1")},
             {"authorization", "Bearer " <> token("2")}
           ]) === {token("2"), :bearer}
  end

  test "cookies" do
    assert SessionToken.set_cookie(token("a"), false) ===
             "pt_session=" <> token("a") <> "; HttpOnly; SameSite=Lax; Path=/; Max-Age=604800"

    assert SessionToken.set_cookie(token("a"), true) ===
             "pt_session=" <>
               token("a") <> "; HttpOnly; SameSite=Lax; Path=/; Max-Age=604800; Secure"

    assert SessionToken.clear_cookie(false) ===
             "pt_session=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0"

    assert SessionToken.clear_cookie(true) ===
             "pt_session=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0; Secure"
  end

  # Not in the Gleam suite -------------------------------------------------------

  test "repeated headers" do
    # The first authorization header with a well-formed bearer token wins.
    assert SessionToken.from_headers([
             {"authorization", "Basic dXNlcjpwYXNz"},
             {"authorization", "Bearer " <> token("1")},
             {"authorization", "Bearer " <> token("2")}
           ]) === {token("1"), :bearer}

    # The first well-formed pt_session cookie across every cookie header wins.
    assert SessionToken.from_headers([
             {"cookie", "theme=dark"},
             {"cookie", "pt_session=nope; pt_session=" <> token("3")},
             {"cookie", "pt_session=" <> token("4")}
           ]) === {token("3"), :cookie}

    assert SessionToken.from_headers([
             {"cookie", "pt_session=" <> token("5")},
             {"authorization", "Bearer nope"},
             {"authorization", "bearer " <> token("6")}
           ]) === {token("6"), :bearer}

    # A cookie needs a cookie header, a bearer token an authorization header.
    assert SessionToken.from_headers([{"set-cookie", "pt_session=" <> token("7")}]) === nil
    assert SessionToken.from_headers([{"authorization", "pt_session=" <> token("8")}]) === nil
    assert SessionToken.from_headers([{"cookie", "Bearer " <> token("9")}]) === nil
    assert SessionToken.from_headers([]) === nil
  end

  test "well formed checks every byte" do
    refute SessionToken.well_formed?("pts_" <> String.duplicate("a", 63) <> <<0xFF>>)
    refute SessionToken.well_formed?("pts_" <> <<0xFF>> <> String.duplicate("a", 63))
    refute SessionToken.well_formed?("pts_" <> String.duplicate("a", 62) <> "é")
    # A combining mark followed by a byte that is not UTF-8.
    refute SessionToken.well_formed?("pts_e" <> <<0xCC, 0x81, 0xFF>> <> String.duplicate("a", 60))
    refute SessionToken.well_formed?(nil)
  end

  test "headers that are not UTF-8 carry no token and never raise" do
    for junk <- [<<0xFF>>, <<0xE2>>, <<0xCC, 0x81, 0xFF>>, <<0xF0, 0x9F>>, "é" <> <<0xFF>>] do
      for value <- [
            junk,
            "Bearer " <> junk,
            junk <> "Bearer " <> token("a"),
            "Bearer " <> token("a") <> junk,
            "Bearer pts_e" <> junk <> String.duplicate("a", 63 - byte_size(junk))
          ] do
        assert SessionToken.from_headers([{"authorization", value}]) === nil
      end

      for value <- [
            junk,
            "pt_session=" <> junk,
            junk <> "=x",
            "pt_session=" <> token("a") <> junk
          ] do
        assert SessionToken.from_headers([{"cookie", value}]) === nil
      end

      # A well-formed token next to such a header or cookie still counts.
      assert SessionToken.from_headers([
               {"cookie", "other=" <> junk <> "; pt_session=" <> token("a")}
             ]) === {token("a"), :cookie}

      assert SessionToken.from_headers([
               {"authorization", junk},
               {"authorization", "Bearer " <> token("b")}
             ]) === {token("b"), :bearer}
    end
  end

  test "parse cookies splits on semicolons and commas" do
    assert SessionToken.parse_cookies("theme=dark; pt_session=abc; other=1") === [
             {"theme", "dark"},
             {"pt_session", "abc"},
             {"other", "1"}
           ]

    assert SessionToken.parse_cookies("a=1,b=2;c=3") === [{"a", "1"}, {"b", "2"}, {"c", "3"}]
    # Names may repeat, and order is kept.
    assert SessionToken.parse_cookies("a=1; a=2") === [{"a", "1"}, {"a", "2"}]
    assert SessionToken.parse_cookies("") === []
    assert SessionToken.parse_cookies(";;, ;") === []
  end

  test "parse cookies splits each pair at its first equals sign and trims" do
    assert SessionToken.parse_cookies("a=b=c") === [{"a", "b=c"}]
    assert SessionToken.parse_cookies("  a  =  1  ") === [{"a", "1"}]
    assert SessionToken.parse_cookies("\ta=1\t;\nb=2\r\n") === [{"a", "1"}, {"b", "2"}]
    # An empty value is kept.
    assert SessionToken.parse_cookies("a=; b= ") === [{"a", ""}, {"b", ""}]
  end

  test "parse cookies drops pairs without a name, an equals sign or a token" do
    assert SessionToken.parse_cookies("=x; a=1") === [{"a", "1"}]
    assert SessionToken.parse_cookies(" = x; a=1") === [{"a", "1"}]
    assert SessionToken.parse_cookies("flag; a=1") === [{"a", "1"}]
    # Inner spaces, tabs, line breaks and form feeds make a pair invalid.
    assert SessionToken.parse_cookies("a b=1; c=d e; f=2") === [{"f", "2"}]

    for separator <- ["\t", "\r", "\n", "\f"] do
      assert SessionToken.parse_cookies("a" <> separator <> "b=1; c=2") === [{"c", "2"}]
      assert SessionToken.parse_cookies("c=2; a=x" <> separator <> "y") === [{"c", "2"}]
    end
  end

  test "parse cookies works on bytes" do
    # A separator counts wherever it is, also right before a combining mark.
    assert SessionToken.parse_cookies("a=1;\u0301b=2") === [{"a", "1"}, {"\u0301b", "2"}]
    assert SessionToken.parse_cookies("a=x \u0301y") === []
    assert SessionToken.parse_cookies("a=\u0301x; b=1") === [{"a", "\u0301x"}, {"b", "1"}]

    # Bytes that are not UTF-8 are kept as they are.
    assert SessionToken.parse_cookies(<<0xFF, "=", 0xFE, "; b=1">>) ===
             [{<<0xFF>>, <<0xFE>>}, {"b", "1"}]
  end
end
