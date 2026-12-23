defmodule InternetOfDogs.Domain.CommunityReportTest do
  @moduledoc "Tests for `InternetOfDogs.Domain.CommunityReport`."

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.{CommunityReport, Time}
  alias InternetOfDogs.PhotoFixtures

  @id "0f8fad5b-d9cb-469f-a165-70867728950e"
  @other "7c9e6679-7425-40de-944b-e07fc1f90ae7"
  @owner "a0000000-0000-4000-8000-00000000000a"

  defp now, do: Time.from_unix_seconds(1_767_225_600)
  defp at(minutes), do: now() |> Time.add_minutes(minutes) |> Time.to_rfc3339()

  defp found(fields \\ %{}) do
    Map.merge(
      %{
        "kind" => "found",
        "size" => "medium",
        "colors" => "black and white",
        "description" => "Friendly, blue bandana",
        "latitude" => -34.6037,
        "longitude" => -58.3816,
        "observed_at" => at(-30),
        "contact_info" => "+54 11 5555 0100"
      },
      fields
    )
  end

  defp lost(fields \\ %{}),
    do: found(Map.merge(%{"kind" => "lost", "pet_name" => "Luna"}, fields))

  defp create(body, guest \\ true) do
    with {:ok, request} <- CommunityReport.decode_create(body),
         do: CommunityReport.validate_create(request, guest, now())
  end

  defp report(fields \\ %{}) do
    Map.merge(
      %{
        id: @id,
        kind: :lost,
        status: :active,
        owner_id: @owner,
        linked_device_id: @other,
        linked_pet_public: false,
        pet_name: "Luna",
        size: "medium",
        colors: "black",
        breed: nil,
        has_collar: "yes",
        custody_state: nil,
        description: "Shy",
        latitude: -34.6,
        longitude: -58.4,
        location_note: nil,
        observed_at: now(),
        expires_at: CommunityReport.expires_at(now()),
        contact_name: "Ana",
        contact_info: "ana@example.com",
        flag_count: 3,
        created_at: now(),
        updated_at: now(),
        photos: [%{id: @other, content_type: "image/jpeg"}],
        update_count: 0
      },
      fields
    )
  end

  defp encode(json), do: Jason.encode!(json)
  defp decode(json), do: json |> encode() |> Jason.decode!()

  describe "creation" do
    test "a found report, with its defaults" do
      assert {:ok, new} = create(found())
      assert new.kind == :found
      assert new.pet_name == nil
      assert new.has_collar == "unknown"
      assert new.custody_state == nil
      assert new.photos == []
      assert new.latitude == -34.6037
      # Thirty days on the map.
      assert new.expires_at == Time.add_minutes(now(), 30 * 24 * 60)
    end

    test "every optional field" do
      assert {:ok, new} =
               create(
                 found(%{
                   "pet_name" => "Rocky?",
                   "breed" => " Labrador ",
                   "has_collar" => "yes",
                   "custody_state" => "with_finder",
                   "location_note" => "By the kiosk",
                   "contact_name" => "Vet clinic"
                 })
               )

      assert {new.pet_name, new.breed, new.has_collar} == {"Rocky?", "Labrador", "yes"}
      assert {new.custody_state, new.location_note} == {"with_finder", "By the kiosk"}
      assert new.contact_name == "Vet clinic"
    end

    test "required fields and enumerations" do
      for name <- ~w(kind size colors description latitude longitude observed_at) do
        assert CommunityReport.decode_create(Map.delete(found(), name)) ==
                 {:error, {"Field", "Nothing", [name]}}
      end

      for {fields, message} <- [
            {%{"kind" => "stolen"}, "kind must be one of: lost, found"},
            {%{"size" => "huge"}, "size must be one of: small, medium, large, unknown"},
            {%{"has_collar" => "maybe"}, "has_collar must be one of: yes, no, unknown"},
            {%{"custody_state" => "sold"}, "custody_state must be one of: with_finder, roaming"},
            {%{"latitude" => 90.1}, "latitude must be between -90.0 and 90.0"},
            {%{"longitude" => -181}, "longitude must be between -180.0 and 180.0"},
            {%{"observed_at" => "yesterday"},
             "observed_at must be an RFC 3339 timestamp with timezone, e.g. 2026-01-01T12:00:00Z"},
            {%{"observed_at" => at(6)}, "observed_at must not be in the future"},
            {%{"observed_at" => at(-366 * 24 * 60)}, "observed_at must be within the last year"}
          ] do
        assert create(found(fields)) == {:error, message}
      end

      assert {:ok, _} = create(found(%{"observed_at" => at(4)}))
    end

    test "text limits count code points of trimmed text, like PostgreSQL" do
      for {name, min, max} <- [
            {"colors", 1, 120},
            {"breed", 1, 80},
            {"description", 1, 1000},
            {"location_note", 1, 200},
            {"contact_name", 1, 80},
            {"contact_info", 3, 160},
            {"pet_name", 1, 80}
          ] do
        assert {:ok, _} = create(found(%{name => String.duplicate("ñ", max)})), name
        assert {:ok, _} = create(found(%{name => "  " <> String.duplicate("a", max) <> "  "}))

        assert create(found(%{name => String.duplicate("a", max + 1)})) ==
                 {:error, "#{name} must be #{min} to #{max} characters long"}
      end

      # One grapheme of many code points.
      zalgo = "e" <> String.duplicate("\u0301", 120)
      assert String.length(zalgo) == 1
      assert {:error, "colors must be" <> _} = create(found(%{"colors" => zalgo}))

      assert create(found(%{"colors" => "  "})) == {:error, "colors must not be empty"}

      assert create(found(%{"contact_info" => "ab"})) ==
               {:error, "contact_info must be 3 to 160 characters long"}

      # Blank optional text is no text.
      assert {:ok, %{breed: nil}} = create(found(%{"breed" => " "}))
    end

    test "control and direction-changing characters are refused" do
      for bad <- ["a\0b", "a\eb", "a\u0085b", "evil\u202Egpj.exe", "a\u2066b"] do
        for name <- ["colors", "description", "contact_info"] do
          assert create(found(%{name => bad})) ==
                   {:error, name <> " must not contain control characters"}
        end
      end

      # Line breaks only where a text box has them.
      assert {:ok, %{description: "a\nb"}} = create(found(%{"description" => "a\r\nb"}))
      assert {:error, _} = create(found(%{"colors" => "a\nb"}))
    end

    test "HTML is kept as text, for clients to render as text" do
      markup = "<img src=x onerror=alert(1)>"
      assert {:ok, %{description: ^markup}} = create(found(%{"description" => markup}))
    end

    test "a lost report needs the pet's name and has no custody state" do
      assert {:ok, %{kind: :lost, pet_name: "Luna"}} = create(lost())

      required = {:error, "pet_name is required for a lost report"}
      assert create(Map.delete(lost(), "pet_name")) == required

      for blank <- [nil, "", " "],
          guest <- [true, false],
          do: assert(create(lost(%{"pet_name" => blank}), guest) == required)

      assert create(lost(%{"custody_state" => "roaming"})) ==
               {:error, "custody_state is only for found reports"}
    end

    test "a visitor must leave contact details; an owner may" do
      body = Map.delete(found(), "contact_info")

      assert create(body, true) ==
               {:error, "contact_info is required without an account, so people can reach you"}

      assert create(Map.put(body, "contact_info", "  "), true) |> elem(0) == :error
      assert {:ok, %{contact_info: nil}} = create(body, false)
    end

    test "only an owner's lost report can be linked to a device" do
      linked = lost(%{"linked_device_id" => String.upcase(@other)}) |> Map.delete("pet_name")
      # The name comes from the device later.
      assert {:ok, %{linked_device_id: @other, pet_name: nil}} = create(linked, false)

      assert create(linked, true) == {:error, "linked_device_id requires signing in"}

      assert create(found(%{"linked_device_id" => @other}), false) ==
               {:error, "linked_device_id is only for lost reports"}

      assert create(lost(%{"linked_device_id" => "nope"}), false) ==
               {:error, "linked_device_id must be a valid UUID"}
    end

    test "photos are checked, stripped and kept in order" do
      photo = fn type, data -> %{"content_type" => type, "data_base64" => Base.encode64(data)} end
      jpeg = photo.("image/jpeg", PhotoFixtures.tagged_jpeg())
      png = photo.("image/png", PhotoFixtures.tagged_png())

      assert {:ok, %{photos: [first, second]}} = create(found(%{"photos" => [png, jpeg]}))
      assert {first.content_type, second.content_type} == {"image/png", "image/jpeg"}
      refute String.contains?(first.data <> second.data, PhotoFixtures.secret())

      assert create(found(%{"photos" => List.duplicate(png, 4)})) ==
               {:error, "A report can have at most 3 photos"}

      assert create(found(%{"photos" => [png, %{png | "data_base64" => "%%%"}]})) ==
               {:error, "photos.1: data_base64 must be base64 (standard alphabet, padded)"}

      assert create(found(%{"photos" => [%{png | "content_type" => "image/gif"}]})) ==
               {:error,
                "photos.0: content_type must be one of: image/jpeg, image/png, image/webp"}

      assert CommunityReport.decode_create(found(%{"photos" => [%{}]})) ==
               {:error, {"Field", "Nothing", ["photos", "0", "content_type"]}}
    end

    test "three photos of the largest size fit in the body limit" do
      base64 = div(InternetOfDogs.Domain.Photo.max_bytes() + 2, 3) * 4
      # Every text field at its limit, each character six bytes of JSON.
      text = 6 * (80 + 120 + 80 + 1000 + 200 + 80 + 160)
      assert 3 * base64 + text + 2000 <= CommunityReport.max_body_bytes()
    end
  end

  describe "management" do
    test "tokens are random, well formed and hashed" do
      token = CommunityReport.generate_token()
      assert token =~ ~r/\Acrt_[A-Za-z0-9_-]{43}\z/
      refute token == CommunityReport.generate_token()
      assert CommunityReport.hash_token(token) == :crypto.hash(:sha256, token)
    end

    test "the owner or the token holder manages a report, nobody else" do
      token = CommunityReport.generate_token()
      hash = CommunityReport.hash_token(token)
      manages? = &CommunityReport.manages?(%{owner_id: &1, token: &2}, &3, &4)

      assert manages?.(@owner, nil, @owner, nil)
      assert manages?.(nil, token, nil, hash)
      assert manages?.(@other, token, @owner, hash)

      refute manages?.(@other, nil, @owner, nil)
      refute manages?.(nil, nil, nil, nil)
      refute manages?.(nil, nil, nil, hash)
      refute manages?.(@owner, nil, nil, hash)
      refute manages?.(nil, CommunityReport.generate_token(), nil, hash)
      refute manages?.(nil, token, @owner, nil)
      refute manages?.(nil, "", nil, hash)
      # The digest itself is not a token.
      refute manages?.(nil, hash, nil, hash)
      refute manages?.(nil, String.trim_leading(token, "crt_"), nil, hash)
    end
  end

  describe "patches" do
    defp patch(body, report \\ report(), guest \\ false) do
      with {:ok, payload} <- CommunityReport.decode_patch(body),
           {:ok, fields} <- CommunityReport.validate_patch(payload),
           do: CommunityReport.apply_patch(report, fields, guest, now())
    end

    test "change the fields present, and keep the report up for another 30 days" do
      old = report(%{expires_at: now(), breed: "Beagle"})

      assert {:ok, patched} =
               patch(%{"colors" => "white", "breed" => nil, "size" => "small"}, old)

      assert patched ==
               %{
                 old
                 | colors: "white",
                   breed: nil,
                   size: "small",
                   expires_at: CommunityReport.expires_at(now())
               }
    end

    test "the pin moves with both coordinates" do
      assert {:ok, %{latitude: 1.0, longitude: 2.5}} =
               patch(%{"latitude" => 1, "longitude" => 2.5})

      assert patch(%{"latitude" => 1}) ==
               {:error, "latitude and longitude must be sent together"}
    end

    test "nothing else can be changed" do
      for name <- ~w(kind status owner_id linked_device_id photos flag_count id nope) do
        assert {:error, "Unknown field: " <> _} = patch(%{name => "x", "colors" => "white"})
      end

      assert {:error, "Request body must include at least one of: " <> _} =
               patch(%{"management_token" => "crt_x"})

      assert {:ok, %{token: "crt_x"}} =
               CommunityReport.decode_patch(%{"management_token" => "crt_x", "colors" => "a"})
    end

    test "follow the rules of a new report" do
      for blank <- [nil, " "],
          do:
            assert(
              patch(%{"pet_name" => blank}) ==
                {:error, "pet_name is required for a lost report"}
            )

      assert patch(%{"custody_state" => "roaming"}) ==
               {:error, "custody_state is only for found reports"}

      assert {:error, "contact_info is required" <> _} =
               patch(%{"contact_info" => nil}, report(), true)

      assert {:ok, %{contact_info: nil}} = patch(%{"contact_info" => nil})
      assert patch(%{"colors" => nil}) == {:error, {"String", "Nil", ["colors"]}}
    end
  end

  describe "updates" do
    defp update(fields, default_author \\ nil) do
      body = Map.merge(%{"kind" => "comment", "author_name" => "Leo", "body" => "Hi"}, fields)

      with {:ok, request} <- CommunityReport.decode_update(body),
           do: CommunityReport.validate_update(request, @id, default_author, now())
    end

    test "comments" do
      assert {:ok, comment} = update(%{})
      assert comment.kind == :comment
      assert {comment.author_name, comment.body} == {"Leo", "Hi"}
      assert {comment.latitude, comment.longitude, comment.observed_at} == {nil, nil, nil}

      assert update(%{"body" => ""}) == {:error, "body must not be empty"}

      assert update(%{"body" => String.duplicate("a", 601)}) ==
               {:error, "body must be 1 to 600 characters long"}

      assert update(%{"latitude" => 1.0, "longitude" => 1.0}) ==
               {:error, "latitude is only for sightings"}

      assert update(%{"linked_report_id" => @other}) ==
               {:error, "linked_report_id is only for match links"}

      assert update(%{"kind" => "like"}) ==
               {:error, "kind must be one of: comment, sighting, match_link"}
    end

    test "a visitor signs; an owner may go by the default name" do
      assert update(%{"author_name" => nil}) ==
               {:error, "author_name is required without an account"}

      assert {:ok, %{author_name: "Ana"}} = update(%{"author_name" => nil}, "Ana")
      assert {:ok, %{author_name: "Leo"}} = update(%{}, "Ana")
    end

    test "sightings need a pin and happen now unless they say when" do
      pin = %{"kind" => "sighting", "latitude" => -34, "longitude" => -58.5}
      assert {:ok, sighting} = update(pin)
      assert {sighting.latitude, sighting.longitude} == {-34.0, -58.5}
      assert sighting.observed_at == now()

      assert {:ok, %{observed_at: earlier}} = update(Map.put(pin, "observed_at", at(-60)))
      assert earlier == Time.add_minutes(now(), -60)

      for missing <- ["latitude", "longitude"] do
        assert update(Map.delete(pin, missing)) ==
                 {:error, "latitude and longitude are required for a sighting"}
      end

      assert update(%{pin | "latitude" => 91}) ==
               {:error, "latitude must be between -90.0 and 90.0"}
    end

    test "match links need another report" do
      link = %{"kind" => "match_link", "linked_report_id" => @other}
      assert {:ok, %{linked_report_id: @other}} = update(link)

      assert update(%{link | "linked_report_id" => nil}) ==
               {:error, "linked_report_id is required for a match link"}

      assert update(%{link | "linked_report_id" => @id}) ==
               {:error, "A report cannot be linked to itself"}

      assert update(%{link | "linked_report_id" => "x"}) ==
               {:error, "linked_report_id must be a valid UUID"}
    end
  end

  test "query parameters" do
    parse = &CommunityReport.parse_query/1
    assert parse.([]) == {:ok, %{kind: nil, status: :active, limit: 200, area: :anywhere}}

    assert parse.([{"kind", "found"}, {"status", "reunited"}, {"limit", "5"}]) ==
             {:ok, %{kind: :found, status: :reunited, limit: 5, area: :anywhere}}

    assert {:ok, %{area: {:circle, 1.0, 2.0, 500.0}}} =
             parse.([{"lat", "1"}, {"lng", "2"}, {"radius_m", "500"}])

    assert {:ok, %{area: {:bounding_box, 1.0, 2.0, 3.0, 4.0}}} =
             parse.([{"min_lat", "1"}, {"max_lat", "2"}, {"min_lng", "3"}, {"max_lng", "4"}])

    assert parse.([{"kind", "x"}]) == {:error, "kind must be one of: lost, found"}
    assert parse.([{"limit", "501"}]) == {:error, "limit must be an integer between 1 and 500"}
    assert {:error, "max_lat is required" <> _} = parse.([{"min_lat", "1"}])

    # Expired and removed reports are nobody's business.
    for status <- ["expired", "removed", ""] do
      assert parse.([{"status", status}]) ==
               {:error, "status must be one of: active, reunited"}
    end
  end

  describe "JSON" do
    test "the listing leaves out contact details, the owner, flags and the link" do
      json = encode(CommunityReport.summary_to_json(report()))

      for secret <- ["ana@example.com", "Ana", @owner, "flag", "owner", "contact", "manage"] do
        refute json =~ secret, secret
      end

      decoded = Jason.decode!(json)
      assert decoded["linked_pet_id"] == nil
      assert decoded["status"] == "active"

      assert decoded["photos"] == [
               %{
                 "id" => @other,
                 "content_type" => "image/jpeg",
                 "url" => "/api/v1/community/reports/#{@id}/photos/#{@other}"
               }
             ]
    end

    test "a linked pet is named only while it is public, or to the manager" do
      public = report(%{linked_pet_public: true})
      assert decode(CommunityReport.summary_to_json(public))["linked_pet_id"] == @other
      assert decode(CommunityReport.detail_to_json(report(), [], false))["linked_pet_id"] == nil
      assert decode(CommunityReport.detail_to_json(report(), [], true))["linked_pet_id"] == @other
    end

    test "the detail shows contact details while the report is active" do
      detail = decode(CommunityReport.detail_to_json(report(), [], false))
      assert {detail["contact_name"], detail["contact_info"]} == {"Ana", "ana@example.com"}
      assert detail["can_manage"] == false

      for status <- [:reunited, :expired] do
        ended = report(%{status: status})
        json = encode(CommunityReport.detail_to_json(ended, [], false))
        refute json =~ "ana@example.com"
        refute json =~ "Ana"
        managed = decode(CommunityReport.detail_to_json(ended, [], true))
        assert managed["contact_info"] == "ana@example.com"
      end
    end

    test "nothing public carries the owner or the flags" do
      for json <- [
            CommunityReport.summary_to_json(report()),
            CommunityReport.detail_to_json(report(), [], true)
          ] do
        refute encode(json) =~ @owner
        refute encode(json) =~ "flag"
      end

      admin = decode(CommunityReport.admin_to_json(Map.put(report(), :owner_email, "a@b.c")))

      assert {admin["owner_id"], admin["owner_email"], admin["flag_count"]} ==
               {@owner, "a@b.c", 3}
    end

    test "updates and lost pets" do
      update = %{
        id: @id,
        kind: :match_link,
        author_name: "Leo",
        body: "Same dog?",
        latitude: nil,
        longitude: nil,
        observed_at: nil,
        created_at: now(),
        linked_report: %{id: @other, kind: :found, status: :active, pet_name: nil}
      }

      assert decode(CommunityReport.update_to_json(update))["linked_report"] ==
               %{"id" => @other, "kind" => "found", "status" => "active", "pet_name" => nil}

      pet = %{
        pet_id: @id,
        name: "Luna",
        owner_handle: "ana-handle",
        status: "lost",
        is_lost: true,
        latitude: 1.0,
        longitude: 2.0,
        is_approximate: false,
        approximate_radius_m: nil,
        recorded_at: now()
      }

      json = encode(CommunityReport.lost_pet_to_json(pet))
      assert %{"pet_id" => @id, "name" => "Luna", "latitude" => 1.0} = Jason.decode!(json)
      refute json =~ "handle"
    end
  end
end
