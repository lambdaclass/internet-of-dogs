defmodule PetTracker.Domain.PasswordTest do
  @moduledoc """
  A port of the Gleam backend's `test/pet_tracker/domain/password_test.gleam`.

  Gleam's `==` compiles to `=:=` and its `!=` to `/=`, so `==` assertions are
  ported as `===` and `!=` assertions as `!==`. Gleam's `Nil` is `:ok` here.

  Added: `base64 decoding matches gleam's bit_array.base64_decode`, which
  pins the decoding rules the Gleam tests do not cover.
  """

  use ExUnit.Case, async: true

  alias PetTracker.Domain.Password

  # A cheap work factor; "hash" covers the production default once.
  @fast 1000

  test "hash uses the phc format" do
    hashed = Password.hash_with_iterations("correct horse", @fast)
    assert ["", "pbkdf2-sha256", "i=1000", salt, derived] = String.split(hashed, "$")
    # 16 and 32 bytes in unpadded base64.
    assert String.length(salt) === 22
    assert String.length(derived) === 43
    refute String.contains?(salt <> derived, "=")
  end

  test "hash" do
    hashed = Password.hash("correct horse battery")
    assert String.starts_with?(hashed, "$pbkdf2-sha256$i=600000$")
    assert Password.verify("correct horse battery", hashed)
  end

  test "hashes are salted" do
    first = Password.hash_with_iterations("correct horse", @fast)
    second = Password.hash_with_iterations("correct horse", @fast)
    assert first !== second
    assert Password.verify("correct horse", first)
    assert Password.verify("correct horse", second)
  end

  test "verify rejects wrong passwords" do
    hashed = Password.hash_with_iterations("correct horse", @fast)
    refute Password.verify("correct horsf", hashed)
    refute Password.verify("", hashed)
    refute Password.verify("correct horse ", hashed)
  end

  # PBKDF2-HMAC-SHA256("password", "salt") test vectors (RFC 7914 section 11
  # lists the c = 1 vector; c = 4096 is the widely published companion).
  test "verify matches known vectors" do
    assert Password.verify(
             "password",
             "$pbkdf2-sha256$i=1$c2FsdA$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs"
           )

    assert Password.verify(
             "password",
             "$pbkdf2-sha256$i=4096$c2FsdA$xeR41ZKIyEGqUw22hFxMjZYok6ABzk4RpJY4c6qYE0o"
           )

    refute Password.verify(
             "password",
             "$pbkdf2-sha256$i=2$c2FsdA$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs"
           )
  end

  test "verify rejects malformed hashes" do
    for stored <- [
          "",
          "plaintext",
          "$pbkdf2-sha256$i=1$c2FsdA",
          "$pbkdf2-sha1$i=1$c2FsdA$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
          "$pbkdf2-sha256$1$c2FsdA$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
          "$pbkdf2-sha256$i=x$c2FsdA$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
          "$pbkdf2-sha256$i=0$c2FsdA$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
          # A tampered work factor must not make verification arbitrarily slow.
          "$pbkdf2-sha256$i=99999999999$c2FsdA$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
          "$pbkdf2-sha256$i=1$$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
          "$pbkdf2-sha256$i=1$c2FsdA==$Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs",
          "$pbkdf2-sha256$i=1$c2FsdA$not*base64"
        ] do
      refute Password.verify("password", stored), stored
    end
  end

  test "dummy verify returns nil" do
    assert Password.dummy_verify("whatever password") === :ok
  end

  test "validate length in bytes" do
    assert {:error, _} = Password.validate("1234567")
    assert Password.validate("12345678") === {:ok, "12345678"}
    assert {:ok, _} = Password.validate(String.duplicate("a", 128))
    assert {:error, _} = Password.validate(String.duplicate("a", 129))
    # "ñ" is 2 bytes: 4 of them are 8 bytes, 65 of them are 130.
    assert {:ok, _} = Password.validate(String.duplicate("ñ", 4))
    assert {:error, _} = Password.validate(String.duplicate("ñ", 65))
    # Passwords are never trimmed.
    assert Password.validate("  spaced  ") === {:ok, "  spaced  "}

    assert Password.validate("short") ===
             {:error, "password must be between 8 and 128 bytes long"}
  end

  # Gleam's `bit_array.base64_decode` pads to a multiple of four bytes (counting
  # every byte) and calls Erlang's `base64:decode/1`, which ignores unused
  # trailing bits and skips whitespace but insists on correct padding.
  test "base64 decoding matches gleam's bit_array.base64_decode" do
    hash = "Eg+2z/z4syxD5yJSVsT4N6hlSMkszDVICAWYfLcL4Xs"
    # "c2FsdB" decodes to "salt" like "c2FsdA".
    assert Password.verify("password", "$pbkdf2-sha256$i=1$c2FsdB$" <> hash)
    # 10 bytes get "==" appended, and the spaces are skipped: "c2FsdA==".
    assert Password.verify("password", "$pbkdf2-sha256$i=1$c2Fs    dA$" <> hash)
    # 8 bytes get no padding, but only 6 of them are base64: "c2FsdA" unpadded.
    refute Password.verify("password", "$pbkdf2-sha256$i=1$c2Fs  dA$" <> hash)
    refute Password.verify("password", "$pbkdf2-sha256$i=1$c2FsdA$" <> hash <> " ")

    derived =
      Base.encode64(:crypto.pbkdf2_hmac(:sha256, "password", "foo", 1, 32), padding: false)

    assert Password.verify("password", "$pbkdf2-sha256$i=1$Zm9v$" <> derived)
    assert Password.verify("password", "$pbkdf2-sha256$i=1$Zm9v    $" <> derived)
    assert Password.verify("password", "$pbkdf2-sha256$i=1$Zm\n9v\n\t\r$" <> derived)
    # Whitespace alone decodes to nothing, and an empty salt never matches.
    refute Password.verify("password", "$pbkdf2-sha256$i=1$    $" <> derived)
    # A length of 1 modulo 4 is never valid base64.
    refute Password.verify("password", "$pbkdf2-sha256$i=1$Zm9vY$" <> derived)
    # `int.parse` accepts an explicit sign.
    assert Password.verify("password", "$pbkdf2-sha256$i=+1$Zm9v$" <> derived)
  end
end
