defmodule PetTracker.Domain.OwnerTest do
  @moduledoc """
  A port of the Gleam backend's `test/pet_tracker/domain/owner_test.gleam`.

  Gleam's `==` compiles to `=:=` and its `!=` to `/=`, so `==` assertions are
  ported as `===`. `Error(json.UnableToDecode(_))` is ported as the exact
  decode error the Gleam decoder reports.

  Added: `validate email matches whole graphemes like gleam`, which pins the
  grapheme-aware splitting the Gleam tests do not cover.
  """

  use ExUnit.Case, async: true

  alias PetTracker.Domain.{Owner, Time, Uuid}

  # `json.parse(text, decoder)`.
  defp parse(text, decoder), do: text |> Jason.decode!() |> decoder.()

  test "normalize email" do
    assert Owner.normalize_email("  Ana.Perez@Example.COM \n") === "ana.perez@example.com"
  end

  test "validate email accepts basic addresses" do
    assert Owner.validate_email(" Ana@Example.com ") === {:ok, "ana@example.com"}

    assert Owner.validate_email("a.b+tag@mail.example.org") ===
             {:ok, "a.b+tag@mail.example.org"}
  end

  test "validate email rejects malformed addresses" do
    for email <- [
          "",
          "ana",
          "@example.com",
          "ana@",
          "ana@example",
          "ana@.com",
          "ana@example.",
          "ana@exa..mple.com",
          "ana@@example.com",
          "a@b@example.com",
          "ana perez@example.com",
          "ana@exa\tmple.com",
          String.duplicate("a", 250) <> "@example.com"
        ] do
      assert Owner.validate_email(email) === {:error, "email must be a valid email address"},
             email
    end
  end

  test "validate display name" do
    assert Owner.validate_display_name("  Ana  ") === {:ok, "Ana"}

    assert Owner.validate_display_name(String.duplicate("a", 60)) ===
             {:ok, String.duplicate("a", 60)}

    assert Owner.validate_display_name("   ") ===
             {:error, "display_name must be between 1 and 60 characters long"}

    assert Owner.validate_display_name(String.duplicate("a", 61)) ===
             {:error, "display_name must be between 1 and 60 characters long"}

    # Counted in code points, like PostgreSQL's char_length: "é" written as
    # "e" plus a combining accent is one grapheme but two code points.
    accented = "e\u0301"

    assert Owner.validate_display_name(String.duplicate(accented, 30)) ===
             {:ok, String.duplicate(accented, 30)}

    assert Owner.validate_display_name(String.duplicate(accented, 31)) ===
             {:error, "display_name must be between 1 and 60 characters long"}
  end

  test "validate registration" do
    assert Owner.validate_registration(%{
             email: " Ana@Example.com",
             password: "correct horse",
             display_name: " Ana "
           }) ===
             {:ok, %{email: "ana@example.com", display_name: "Ana", password: "correct horse"}}

    assert {:error, "password must be between 8 and 128 bytes long"} =
             Owner.validate_registration(%{
               email: "ana@example.com",
               password: "short",
               display_name: "Ana"
             })

    assert {:error, "email must be a valid email address"} =
             Owner.validate_registration(%{
               email: "nope",
               password: "correct horse",
               display_name: "Ana"
             })
  end

  test "decoders" do
    assert parse(
             ~s({"email":"a@b.co","password":"12345678","display_name":"A"}),
             &Owner.decode_register/1
           ) === {:ok, %{email: "a@b.co", password: "12345678", display_name: "A"}}

    assert parse(~s({"email":"a@b.co"}), &Owner.decode_login/1) ===
             {:error, {"Field", "Nothing", ["password"]}}
  end

  test "to json never carries the password hash" do
    assert {:ok, id} = Uuid.parse("a0000000-0000-4000-8000-00000000000a")

    encoded =
      Jason.encode!(
        Owner.to_json(%{
          id: id,
          email: "ana@example.com",
          display_name: "Ana",
          created_at: Time.from_unix_seconds(1_767_225_600),
          community_handle: nil
        })
      )

    fields = Jason.decode!(encoded)

    assert Enum.sort(Map.keys(fields)) ===
             ["community_handle", "created_at", "display_name", "email", "id"]

    assert Map.fetch(fields, "community_handle") === {:ok, nil}
    refute String.contains?(encoded, "password")
  end

  defp parse_profile_patch(body) do
    assert {:ok, request} = parse(body, &Owner.decode_profile_patch/1)
    Owner.validate_profile_patch(request)
  end

  test "profile patch sets and clears the handle" do
    assert parse_profile_patch(~s({"community_handle": "  Ana "})) ===
             {:ok, %{community_handle: "Ana"}}

    assert parse_profile_patch(~s({"community_handle": null})) ===
             {:ok, %{community_handle: nil}}

    # Exactly 40 code points, multi-byte included.
    forty = String.duplicate("ñ", 40)

    assert parse_profile_patch(~s({"community_handle": ") <> forty <> ~s("})) ===
             {:ok, %{community_handle: forty}}
  end

  test "profile patch rejects invalid bodies" do
    length_error =
      {:error, "community_handle must be between 1 and 40 characters long (use null to clear it)"}

    assert parse_profile_patch(~s({"community_handle": ""})) === length_error
    assert parse_profile_patch(~s({"community_handle": "   "})) === length_error

    assert parse_profile_patch(~s({"community_handle": ") <> String.duplicate("a", 41) <> ~s("})) ===
             length_error

    assert parse_profile_patch("{}") ===
             {:error, "Request body must include at least one of: community_handle"}

    assert parse_profile_patch(~s({"community_handle": "Ana", "display_name": "X"})) ===
             {:error, "Unknown field: display_name (allowed: community_handle)"}

    assert parse(~s({"community_handle": 7}), &Owner.decode_profile_patch/1) ===
             {:error, {"String", "Int", ["community_handle"]}}

    assert parse("[]", &Owner.decode_profile_patch/1) === {:error, {"Dict", "List", []}}
  end

  test "demo account to json lists only public fields" do
    encoded =
      Jason.encode!(
        Owner.demo_account_to_json(%{
          email: "sofia@demo.local",
          display_name: "Sofía",
          pet_count: 2
        })
      )

    fields = Jason.decode!(encoded)
    assert Enum.sort(Map.keys(fields)) === ["display_name", "email", "pet_count"]
    assert Map.fetch(fields, "pet_count") === {:ok, 2}
    refute String.contains?(encoded, "password")
    assert Owner.demo_email_suffix() === "@demo.local"
  end

  # Not in the Gleam suite -------------------------------------------------------

  test "validate email matches whole graphemes like gleam" do
    # `string.split` works on graphemes: an "@" or "." followed by a
    # combining mark is part of another grapheme and splits nothing.
    assert Owner.validate_email("ana@\u0301example.com") ===
             {:error, "email must be a valid email address"}

    assert Owner.validate_email("ana@example.\u0301com") ===
             {:error, "email must be a valid email address"}

    # Combining marks elsewhere are fine; whitespace graphemes are not.
    assert Owner.validate_email("jose\u0301@example.com") === {:ok, "jose\u0301@example.com"}

    assert Owner.validate_email("ana@exa\u2028mple.com") ===
             {:error, "email must be a valid email address"}
  end
end
