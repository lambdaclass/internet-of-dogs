defmodule InternetOfDogs.Domain.OwnerTest do
  @moduledoc """
  Ported from the original Gleam backend's tests.

  Gleam's `==` compiles to `=:=` and its `!=` to `/=`, so `==` assertions are
  ported as `===`. `Error(json.UnableToDecode(_))` is ported as the exact
  decode error the Gleam decoder reports.

  Added: `validate email matches whole graphemes like gleam`, which pins the
  grapheme-aware splitting the Gleam tests do not cover.
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.{Owner, Time, Uuid}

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

  test "dev session body: a string email and an optional display name" do
    assert parse(~s({"email":"a@b.co"}), &Owner.decode_dev_session/1) ===
             {:ok, %{email: "a@b.co", display_name: nil}}

    assert parse(~s({"email":"a@b.co","display_name":null}), &Owner.decode_dev_session/1) ===
             {:ok, %{email: "a@b.co", display_name: nil}}

    assert parse(~s({"email":"a@b.co","display_name":" A "}), &Owner.decode_dev_session/1) ===
             {:ok, %{email: "a@b.co", display_name: " A "}}

    assert parse("{}", &Owner.decode_dev_session/1) === {:error, {"Field", "Nothing", ["email"]}}

    assert parse(~s({"email":1}), &Owner.decode_dev_session/1) ===
             {:error, {"String", "Int", ["email"]}}

    assert parse(~s({"email":null}), &Owner.decode_dev_session/1) ===
             {:error, {"String", "Nil", ["email"]}}

    assert parse(~s({"email":"a@b.co","display_name":7}), &Owner.decode_dev_session/1) ===
             {:error, {"String", "Int", ["display_name"]}}

    assert parse("[]", &Owner.decode_dev_session/1) === {:error, {"Dict", "List", []}}
  end

  test "dev session body: a role, a password and other keys are ignored" do
    body = ~s({"email":"a@b.co","display_name":"A","role":"admin","password":"x","id":"y"})

    assert {:ok, request} = parse(body, &Owner.decode_dev_session/1)
    assert request === %{email: "a@b.co", display_name: "A"}
    assert {:ok, validated} = Owner.validate_dev_session(request)
    assert validated === %{email: "a@b.co", display_name: "A"}
    refute Map.has_key?(validated, :role)
  end

  test "validate dev session: the email, then the display name" do
    assert Owner.validate_dev_session(%{email: " Ana@Example.com", display_name: " Ana "}) ===
             {:ok, %{email: "ana@example.com", display_name: "Ana"}}

    assert Owner.validate_dev_session(%{email: "nope", display_name: "   "}) ===
             {:error, "email must be a valid email address"}

    for name <- ["", "   ", String.duplicate("a", 61)] do
      assert Owner.validate_dev_session(%{email: "ana@example.com", display_name: name}) ===
               {:error, "display_name must be between 1 and 60 characters long"},
             inspect(name)
    end
  end

  test "validate dev session: without a display name, the email's local part" do
    assert Owner.validate_dev_session(%{email: " Ana.Perez@Example.com ", display_name: nil}) ===
             {:ok, %{email: "ana.perez@example.com", display_name: "ana.perez"}}

    # Cut to 60 code points, multi-byte included.
    long = String.duplicate("ñ", 70)

    assert {:ok, %{display_name: name}} =
             Owner.validate_dev_session(%{email: long <> "@example.com", display_name: nil})

    assert name === String.duplicate("ñ", 60)
    assert Owner.validate_display_name(name) === {:ok, name}

    assert Owner.dev_session_display_name("sofia@demo.local") === "sofia"
    assert Owner.dev_session_display_name("ci-admin@example.com") === "ci-admin"
    # Nothing usable is left: the fallback name.
    assert Owner.dev_session_display_name("@example.com") === "Dev User"
    assert Owner.dev_session_display_name("") === "Dev User"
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
          community_handle: nil,
          role: :owner
        })
      )

    fields = Jason.decode!(encoded)

    assert Enum.sort(Map.keys(fields)) ===
             ["community_handle", "created_at", "display_name", "email", "id", "role"]

    assert Map.fetch(fields, "community_handle") === {:ok, nil}
    assert Map.fetch(fields, "role") === {:ok, "owner"}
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
          pet_count: 2,
          role: :owner
        })
      )

    fields = Jason.decode!(encoded)
    assert Enum.sort(Map.keys(fields)) === ["display_name", "email", "pet_count", "role"]
    assert Map.fetch(fields, "pet_count") === {:ok, 2}
    assert Map.fetch(fields, "role") === {:ok, "owner"}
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

  # Platform admin roles ---------------------------------------------------------

  test "roles round-trip through their strings" do
    for role <- [:owner, :admin] do
      assert Owner.role_from_string(Owner.role_to_string(role)) === {:ok, role}
    end

    assert Owner.role_to_string(:owner) === "owner"
    assert Owner.role_to_string(:admin) === "admin"

    for raw <- ["Admin", "ADMIN", " admin", "superuser", "", nil, 1, true] do
      assert Owner.role_from_string(raw) === {:error, "role must be one of: owner, admin"},
             inspect(raw)
    end
  end

  test "admin? checks owners and roles" do
    assert Owner.admin?(:admin)
    refute Owner.admin?(:owner)
    assert Owner.admin?(%{role: :admin})
    refute Owner.admin?(%{role: :owner})
    refute Owner.admin?(nil)
  end

  test "to json carries the role right after the community handle" do
    {:ok, id} = Uuid.parse("a0000000-0000-4000-8000-00000000000a")

    json =
      Owner.to_json(%{
        id: id,
        email: "ops@example.com",
        display_name: "Ops",
        created_at: Time.from_unix_seconds(1_767_225_600),
        community_handle: "Ops",
        role: :admin
      })

    assert Enum.map(json.values, &elem(&1, 0)) ===
             ["id", "email", "display_name", "community_handle", "role", "created_at"]

    assert Jason.decode!(Jason.encode!(json))["role"] === "admin"

    demo =
      Owner.demo_account_to_json(%{
        email: "admin@demo.local",
        display_name: "Admin",
        pet_count: 0,
        role: :admin
      })

    assert Enum.map(demo.values, &elem(&1, 0)) === ["email", "display_name", "pet_count", "role"]
    assert Jason.decode!(Jason.encode!(demo))["role"] === "admin"
  end

  test "demo login body: a string email, nothing else is read" do
    assert parse(~s({"email":"sofia@demo.local"}), &Owner.decode_demo_login/1) ===
             {:ok, %{email: "sofia@demo.local"}}

    # A password is ignored: demo logins never take one.
    assert parse(~s({"email":"sofia@demo.local","password":"x"}), &Owner.decode_demo_login/1) ===
             {:ok, %{email: "sofia@demo.local"}}

    assert parse("{}", &Owner.decode_demo_login/1) === {:error, {"Field", "Nothing", ["email"]}}
    assert {:error, _} = parse(~s({"email":1}), &Owner.decode_demo_login/1)
    assert {:error, _} = parse(~s({"email":null}), &Owner.decode_demo_login/1)
    assert parse("[]", &Owner.decode_demo_login/1) === {:error, {"Dict", "List", []}}
  end

  test "demo emails end with @demo.local once normalised" do
    for email <- ["sofia@demo.local", "admin@demo.local", "@demo.local"] do
      assert Owner.demo_email?(email), email
    end

    assert Owner.demo_email?(Owner.normalize_email("  Sofia@Demo.LOCAL "))

    for email <- [
          "sofia@example.com",
          "sofia@demo.local.evil.example",
          "sofia@demo-local",
          "sofia@notdemo.localhost",
          "demo.local@example.com",
          ""
        ] do
      refute Owner.demo_email?(email), email
    end
  end
end
