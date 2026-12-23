defmodule InternetOfDogs.Domain.CommunityReport do
  @moduledoc """
  Community Lost & Found reports: a dog somebody found, or a dog somebody
  lost, posted on the public map by an owner or by a visitor without an
  account.

  Everything here is public by design, except:

  - `owner_id`, `flag_count` and the management token (only its digest is
    stored), which no public response or event ever carries;
  - the contact details, which only the detail of an active report shows
    (`detail_to_json/3`): the listing and the live events leave them out, so
    they cannot be collected in bulk, and they disappear when the report
    ends;
  - `linked_device_id`, which is shown (as `linked_pet_id`) only while that
    collar's pet is itself on the public map as lost, or to whoever manages
    the report.

  A report without an account is managed with a secret `crt_` token returned
  once, when it is created (`generate_token/0`).

  The position is the pin the reporter dropped. Collar positions never get
  here.
  """

  alias InternetOfDogs.Domain.{Community, Decode, Photo, QueryParams, Time, Uuid, Validation}

  @token_prefix "crt_"
  @token_bytes 32

  # How long a report stays on the map after it was posted or last edited.
  @ttl_minutes 30 * 24 * 60
  # Clocks differ: this much in the future still counts as now.
  @future_tolerance_minutes 5
  @max_age_minutes 365 * 24 * 60

  @default_limit 200
  @max_limit 500

  # Three photos of 2 MiB in base64, plus the text fields.
  @max_body_bytes 8_600_000

  @text_limits %{
    "pet_name" => {1, 80},
    "colors" => {1, 120},
    "breed" => {1, 80},
    "description" => {1, 1000},
    "location_note" => {1, 200},
    "contact_name" => {1, 80},
    "contact_info" => {3, 160},
    "author_name" => {1, 60},
    "body" => {1, 600}
  }
  @multiline ["description", "body"]

  @editable_fields [
    "pet_name",
    "size",
    "colors",
    "breed",
    "has_collar",
    "custody_state",
    "description",
    "latitude",
    "longitude",
    "location_note",
    "observed_at",
    "contact_name",
    "contact_info"
  ]
  # Fields a patch may clear with `null`.
  @nullable_fields [
    "pet_name",
    "breed",
    "custody_state",
    "location_note",
    "contact_name",
    "contact_info"
  ]

  @sizes ["small", "medium", "large", "unknown"]
  @collar_answers ["yes", "no", "unknown"]
  @custody_states ["with_finder", "roaming"]
  @update_kinds ["comment", "sighting", "match_link"]

  @type kind :: :lost | :found
  @type status :: :active | :reunited | :expired | :removed
  @type update_kind :: :comment | :sighting | :match_link

  @typedoc """
  A stored report. `status` is what it is at the time it was read: an active
  report past `expires_at` is `:expired`. `linked_pet_public` says whether
  the linked collar's pet is on the public map as lost.
  """
  @type t :: %{
          id: Uuid.t(),
          kind: kind(),
          status: status(),
          owner_id: Uuid.t() | nil,
          linked_device_id: Uuid.t() | nil,
          linked_pet_public: boolean(),
          pet_name: String.t() | nil,
          size: String.t(),
          colors: String.t(),
          breed: String.t() | nil,
          has_collar: String.t(),
          custody_state: String.t() | nil,
          description: String.t(),
          latitude: float(),
          longitude: float(),
          location_note: String.t() | nil,
          observed_at: Time.t(),
          expires_at: Time.t(),
          contact_name: String.t() | nil,
          contact_info: String.t() | nil,
          flag_count: non_neg_integer(),
          created_at: Time.t(),
          updated_at: Time.t(),
          photos: [%{id: Uuid.t(), content_type: String.t()}],
          update_count: non_neg_integer()
        }

  @typedoc "A validated new report. `pet_name` may still be `nil` for a linked one."
  @type new_report :: %{
          kind: kind(),
          linked_device_id: Uuid.t() | nil,
          pet_name: String.t() | nil,
          size: String.t(),
          colors: String.t(),
          breed: String.t() | nil,
          has_collar: String.t(),
          custody_state: String.t() | nil,
          description: String.t(),
          latitude: float(),
          longitude: float(),
          location_note: String.t() | nil,
          observed_at: Time.t(),
          expires_at: Time.t(),
          contact_name: String.t() | nil,
          contact_info: String.t() | nil,
          photos: [Photo.t()]
        }

  @typedoc "A comment, a sighting pin, or a link to a report of the other kind."
  @type update :: %{
          id: Uuid.t(),
          kind: update_kind(),
          author_name: String.t(),
          body: String.t(),
          latitude: float() | nil,
          longitude: float() | nil,
          observed_at: Time.t() | nil,
          created_at: Time.t(),
          linked_report: linked_report() | nil
        }

  @typedoc "The report at the other end of a match link."
  @type linked_report :: %{
          id: Uuid.t(),
          kind: kind(),
          status: status(),
          pet_name: String.t() | nil
        }

  @typedoc "Who is asking to manage a report: an owner, a token holder, both or neither."
  @type caller :: %{owner_id: Uuid.t() | nil, token: String.t() | nil}

  @typedoc "Filters of `GET /api/v1/community/reports`."
  @type reports_query :: %{
          kind: kind() | nil,
          status: :active | :reunited,
          limit: pos_integer(),
          area: QueryParams.area()
        }

  @doc "The largest body `POST /api/v1/community/reports` accepts."
  @spec max_body_bytes() :: pos_integer()
  def max_body_bytes, do: @max_body_bytes

  @doc "When a report posted or edited at `now` leaves the map: 30 days later."
  @spec expires_at(Time.t()) :: Time.t()
  def expires_at(now), do: Time.add_minutes(now, @ttl_minutes)

  # Management tokens ------------------------------------------------------

  @doc "A new management token: `crt_` and 32 random bytes in base64url."
  @spec generate_token() :: String.t()
  def generate_token do
    @token_prefix <> Base.url_encode64(:crypto.strong_rand_bytes(@token_bytes), padding: false)
  end

  @doc "The SHA-256 digest stored in `community_reports.management_token_hash`."
  @spec hash_token(String.t()) :: <<_::256>>
  def hash_token(token), do: :crypto.hash(:sha256, token)

  @doc """
  Whether `caller` may edit and resolve a report: the owner who posted it,
  or whoever holds its management token (compared in constant time).
  """
  @spec manages?(caller(), Uuid.t() | nil, binary() | nil) :: boolean()
  def manages?(caller, owner_id, token_hash) do
    (owner_id != nil and caller.owner_id == owner_id) or
      token_matches?(caller.token, token_hash)
  end

  defp token_matches?(@token_prefix <> _ = token, <<hash::binary-size(32)>>),
    do: Plug.Crypto.secure_compare(hash_token(token), hash)

  defp token_matches?(_token, _hash), do: false

  # Enumerations -----------------------------------------------------------

  @spec kind_to_string(kind()) :: String.t()
  def kind_to_string(:lost), do: "lost"
  def kind_to_string(:found), do: "found"

  @spec kind_from_string(term()) :: {:ok, kind()} | {:error, String.t()}
  def kind_from_string("lost"), do: {:ok, :lost}
  def kind_from_string("found"), do: {:ok, :found}
  def kind_from_string(_), do: {:error, "kind must be one of: lost, found"}

  @spec status_to_string(status()) :: String.t()
  def status_to_string(:active), do: "active"
  def status_to_string(:reunited), do: "reunited"
  def status_to_string(:expired), do: "expired"
  def status_to_string(:removed), do: "removed"

  @spec status_from_string(term()) :: {:ok, status()} | {:error, String.t()}
  def status_from_string("active"), do: {:ok, :active}
  def status_from_string("reunited"), do: {:ok, :reunited}
  def status_from_string("expired"), do: {:ok, :expired}
  def status_from_string("removed"), do: {:ok, :removed}

  def status_from_string(_),
    do: {:error, "status must be one of: active, reunited, expired, removed"}

  @spec update_kind_to_string(update_kind()) :: String.t()
  def update_kind_to_string(:comment), do: "comment"
  def update_kind_to_string(:sighting), do: "sighting"
  def update_kind_to_string(:match_link), do: "match_link"

  @spec update_kind_from_string(term()) :: {:ok, update_kind()} | {:error, String.t()}
  def update_kind_from_string("comment"), do: {:ok, :comment}
  def update_kind_from_string("sighting"), do: {:ok, :sighting}
  def update_kind_from_string("match_link"), do: {:ok, :match_link}

  def update_kind_from_string(_),
    do: {:error, "kind must be one of: " <> Enum.join(@update_kinds, ", ")}

  # Creation ---------------------------------------------------------------

  @doc """
  Decode the body of `POST /api/v1/community/reports`. The keys of the
  result are the JSON ones; absent and `null` optional fields are `nil`.
  """
  @spec decode_create(term()) :: Decode.result(map())
  def decode_create(body) do
    decode_fields(body, [
      {"kind", :required, &Decode.string/1},
      {"linked_device_id", :optional, &Decode.string/1},
      {"pet_name", :optional, &Decode.string/1},
      {"size", :required, &Decode.string/1},
      {"colors", :required, &Decode.string/1},
      {"breed", :optional, &Decode.string/1},
      {"has_collar", :optional, &Decode.string/1},
      {"custody_state", :optional, &Decode.string/1},
      {"description", :required, &Decode.string/1},
      {"latitude", :required, &Decode.number/1},
      {"longitude", :required, &Decode.number/1},
      {"location_note", :optional, &Decode.string/1},
      {"observed_at", :required, &Decode.string/1},
      {"contact_name", :optional, &Decode.string/1},
      {"contact_info", :optional, &Decode.string/1},
      {"photos", :optional, Decode.list(&decode_photo/1)}
    ])
  end

  defp decode_photo(photo) do
    decode_fields(photo, [
      {"content_type", :required, &Decode.string/1},
      {"data_base64", :required, &Decode.string/1}
    ])
  end

  defp decode_fields(body, fields) do
    Enum.reduce_while(fields, {:ok, %{}}, fn {name, presence, inner}, {:ok, acc} ->
      decoded =
        case presence do
          :required -> Decode.field(body, name, inner)
          :optional -> Decode.nullable_field(body, name, inner)
        end

      case decoded do
        {:ok, value} -> {:cont, {:ok, Map.put(acc, name, value)}}
        {:error, _} = error -> {:halt, error}
      end
    end)
  end

  @doc """
  Validate a new report posted at `now`; `guest` when it comes without an
  account. A guest must leave contact details (nobody could reach them
  otherwise) and cannot link a collar. A lost dog needs its name, except a
  linked one, which takes its pet's.
  """
  @spec validate_create(map(), boolean(), Time.t()) :: {:ok, new_report()} | {:error, String.t()}
  def validate_create(request, guest, now) do
    with {:ok, kind} <- kind_from_string(request["kind"]),
         {:ok, linked_device_id} <- linked_device(request["linked_device_id"], kind, guest),
         {:ok, pet_name} <- pet_name(request["pet_name"], kind, linked_device_id),
         {:ok, size} <- one_of(request["size"], "size", @sizes),
         {:ok, colors} <- text(request["colors"], "colors"),
         {:ok, breed} <- optional_text(request["breed"], "breed"),
         {:ok, has_collar} <-
           one_of(request["has_collar"] || "unknown", "has_collar", @collar_answers),
         {:ok, custody_state} <- custody_state(request["custody_state"], kind),
         {:ok, description} <- text(request["description"], "description"),
         {:ok, latitude} <- Validation.latitude(request["latitude"], "latitude"),
         {:ok, longitude} <- Validation.longitude(request["longitude"], "longitude"),
         {:ok, location_note} <- optional_text(request["location_note"], "location_note"),
         {:ok, observed_at} <- observed_at(request["observed_at"], now),
         {:ok, contact_name} <- optional_text(request["contact_name"], "contact_name"),
         {:ok, contact_info} <- contact_info(request["contact_info"], guest),
         {:ok, photos} <- photos(request["photos"] || []) do
      {:ok,
       %{
         kind: kind,
         linked_device_id: linked_device_id,
         pet_name: pet_name,
         size: size,
         colors: colors,
         breed: breed,
         has_collar: has_collar,
         custody_state: custody_state,
         description: description,
         latitude: latitude,
         longitude: longitude,
         location_note: location_note,
         observed_at: observed_at,
         expires_at: expires_at(now),
         contact_name: contact_name,
         contact_info: contact_info,
         photos: photos
       }}
    end
  end

  defp linked_device(nil, _kind, _guest), do: {:ok, nil}

  defp linked_device(_raw, _kind, true),
    do: {:error, "linked_device_id requires signing in"}

  defp linked_device(_raw, :found, _guest),
    do: {:error, "linked_device_id is only for lost reports"}

  defp linked_device(raw, :lost, false) do
    case Uuid.parse(raw) do
      {:ok, id} -> {:ok, id}
      :error -> {:error, "linked_device_id must be a valid UUID"}
    end
  end

  defp pet_name(raw, kind, linked_device_id) do
    with {:ok, nil} when kind == :lost and linked_device_id == nil <-
           optional_text(raw, "pet_name"),
         do: {:error, "pet_name is required for a lost report"}
  end

  defp custody_state(nil, _kind), do: {:ok, nil}

  defp custody_state(_raw, :lost),
    do: {:error, "custody_state is only for found reports"}

  defp custody_state(raw, :found), do: one_of(raw, "custody_state", @custody_states)

  defp contact_info(nil, true),
    do: {:error, "contact_info is required without an account, so people can reach you"}

  defp contact_info(raw, _guest), do: optional_text(raw, "contact_info")

  defp observed_at(raw, now) do
    with {:ok, observed_at} <- Validation.rfc3339(raw, "observed_at") do
      cond do
        observed_at > Time.add_minutes(now, @future_tolerance_minutes) ->
          {:error, "observed_at must not be in the future"}

        observed_at < Time.add_minutes(now, -@max_age_minutes) ->
          {:error, "observed_at must be within the last year"}

        true ->
          {:ok, observed_at}
      end
    end
  end

  defp photos(photos) do
    if length(photos) > Photo.max_photos() do
      {:error, "A report can have at most #{Photo.max_photos()} photos"}
    else
      photos
      |> Enum.with_index()
      |> Enum.reduce_while({:ok, []}, fn {photo, index}, {:ok, acc} ->
        with {:ok, data} <- decode_base64(photo["data_base64"]),
             {:ok, sanitized} <- Photo.sanitize(photo["content_type"], data) do
          {:cont, {:ok, [sanitized | acc]}}
        else
          {:error, message} -> {:halt, {:error, "photos.#{index}: " <> message}}
        end
      end)
      |> case do
        {:ok, sanitized} -> {:ok, Enum.reverse(sanitized)}
        error -> error
      end
    end
  end

  defp decode_base64(encoded) do
    case Base.decode64(encoded) do
      {:ok, data} -> {:ok, data}
      :error -> {:error, "data_base64 must be base64 (standard alphabet, padded)"}
    end
  end

  # Partial updates --------------------------------------------------------

  @doc """
  Decode the body of `PATCH /api/v1/community/reports/:id` into the
  editable fields it has and the `management_token` it may carry (see
  `decode_manage/1`).
  """
  @spec decode_patch(term()) :: Decode.result(%{fields: map(), token: String.t() | nil})
  def decode_patch(body) do
    with {:ok, keys} <- Decode.object_keys(body),
         {:ok, %{token: token}} <- decode_manage(body),
         {:ok, fields} <-
           body
           |> Map.keys()
           |> Enum.filter(&(&1 in @editable_fields))
           |> Enum.sort()
           |> Enum.map(&{&1, :required, patch_decoder(&1)})
           |> then(&decode_fields(body, &1)) do
      {:ok, %{keys: keys, fields: fields, token: token}}
    end
  end

  defp patch_decoder(name) when name in ["latitude", "longitude"], do: &Decode.number/1
  defp patch_decoder(name) when name in @nullable_fields, do: Decode.optional(&Decode.string/1)
  defp patch_decoder(_name), do: &Decode.string/1

  @doc """
  Decode the optional body of a request to manage a report: an object with
  an optional `management_token`, for clients that cannot send the
  `x-management-token` header.
  """
  @spec decode_manage(term()) :: Decode.result(%{token: String.t() | nil})
  def decode_manage(body) do
    with {:ok, token} <- Decode.nullable_field(body, "management_token", &Decode.string/1),
         do: {:ok, %{token: token}}
  end

  @doc """
  Check that every key of a patch is editable and that it changes
  something. Moving the pin takes both coordinates.
  """
  @spec validate_patch(%{keys: [String.t()], fields: map()}) ::
          {:ok, map()} | {:error, String.t()}
  def validate_patch(%{keys: keys, fields: fields}) do
    with :ok <- Validation.check_patch_fields(keys, @editable_fields, ["management_token"]) do
      if Map.has_key?(fields, "latitude") == Map.has_key?(fields, "longitude"),
        do: {:ok, fields},
        else: {:error, "latitude and longitude must be sent together"}
    end
  end

  @doc """
  The report with the fields of a validated patch, under the rules of a new
  one: `guest` reports keep their contact details, lost ones their name. An
  edit at `now` keeps the report on the map for another 30 days.
  """
  @spec apply_patch(t(), map(), boolean(), Time.t()) :: {:ok, t()} | {:error, String.t()}
  def apply_patch(report, fields, guest, now) do
    fields
    |> Enum.sort()
    |> Enum.reduce_while({:ok, report}, fn {name, raw}, {:ok, acc} ->
      case patch_field(name, raw, report, guest, now) do
        {:ok, value} -> {:cont, {:ok, Map.put(acc, String.to_existing_atom(name), value)}}
        {:error, _} = error -> {:halt, error}
      end
    end)
    |> case do
      {:ok, patched} -> {:ok, %{patched | expires_at: expires_at(now)}}
      error -> error
    end
  end

  defp patch_field("pet_name", raw, report, _guest, _now), do: pet_name(raw, report.kind, nil)
  defp patch_field("size", raw, _report, _guest, _now), do: one_of(raw, "size", @sizes)

  defp patch_field("has_collar", raw, _report, _guest, _now),
    do: one_of(raw, "has_collar", @collar_answers)

  defp patch_field("custody_state", raw, report, _guest, _now),
    do: custody_state(raw, report.kind)

  defp patch_field("latitude", raw, _report, _guest, _now),
    do: Validation.latitude(raw, "latitude")

  defp patch_field("longitude", raw, _report, _guest, _now),
    do: Validation.longitude(raw, "longitude")

  defp patch_field("observed_at", raw, _report, _guest, now), do: observed_at(raw, now)
  defp patch_field("contact_info", raw, _report, guest, _now), do: contact_info(raw, guest)

  defp patch_field(name, raw, _report, _guest, _now) when name in ["colors", "description"],
    do: text(raw, name)

  defp patch_field(name, raw, _report, _guest, _now), do: optional_text(raw, name)

  # Comments, sightings and links ------------------------------------------

  @doc "Decode the body of `POST /api/v1/community/reports/:id/updates`."
  @spec decode_update(term()) :: Decode.result(map())
  def decode_update(body) do
    decode_fields(body, [
      {"kind", :required, &Decode.string/1},
      {"author_name", :optional, &Decode.string/1},
      {"body", :required, &Decode.string/1},
      {"latitude", :optional, &Decode.number/1},
      {"longitude", :optional, &Decode.number/1},
      {"observed_at", :optional, &Decode.string/1},
      {"linked_report_id", :optional, &Decode.string/1}
    ])
  end

  @doc """
  Validate an update of report `report_id` posted at `now`. A sighting needs
  a pin (seen now unless it says when), a match link the other report, and
  neither field goes with another kind. `default_author` names a signed-in
  author who gives no name; a visitor (`nil`) must give one.
  """
  @spec validate_update(map(), Uuid.t(), String.t() | nil, Time.t()) ::
          {:ok, map()} | {:error, String.t()}
  def validate_update(request, report_id, default_author, now) do
    with {:ok, kind} <- update_kind_from_string(request["kind"]),
         {:ok, author_name} <- author_name(request["author_name"], default_author),
         {:ok, body} <- text(request["body"], "body"),
         {:ok, {latitude, longitude, observed_at}} <- sighting(kind, request, now),
         {:ok, linked_report_id} <- match_link(kind, request["linked_report_id"], report_id) do
      {:ok,
       %{
         kind: kind,
         author_name: author_name,
         body: body,
         latitude: latitude,
         longitude: longitude,
         observed_at: observed_at,
         linked_report_id: linked_report_id
       }}
    end
  end

  defp author_name(nil, nil), do: {:error, "author_name is required without an account"}
  defp author_name(nil, default_author), do: {:ok, default_author}
  defp author_name(raw, _default_author), do: text(raw, "author_name")

  defp sighting(:sighting, %{"latitude" => latitude, "longitude" => longitude} = request, now)
       when is_float(latitude) and is_float(longitude) do
    with {:ok, latitude} <- Validation.latitude(latitude, "latitude"),
         {:ok, longitude} <- Validation.longitude(longitude, "longitude"),
         {:ok, observed_at} <- sighting_time(request["observed_at"], now),
         do: {:ok, {latitude, longitude, observed_at}}
  end

  defp sighting(:sighting, _request, _now),
    do: {:error, "latitude and longitude are required for a sighting"}

  defp sighting(_kind, request, _now) do
    case Enum.find(["latitude", "longitude", "observed_at"], &(request[&1] != nil)) do
      nil -> {:ok, {nil, nil, nil}}
      name -> {:error, name <> " is only for sightings"}
    end
  end

  defp sighting_time(nil, now), do: {:ok, now}
  defp sighting_time(raw, now), do: observed_at(raw, now)

  defp match_link(:match_link, nil, _report_id),
    do: {:error, "linked_report_id is required for a match link"}

  defp match_link(:match_link, raw, report_id) do
    case Uuid.parse(raw) do
      {:ok, ^report_id} -> {:error, "A report cannot be linked to itself"}
      {:ok, id} -> {:ok, id}
      :error -> {:error, "linked_report_id must be a valid UUID"}
    end
  end

  defp match_link(_kind, nil, _report_id), do: {:ok, nil}

  defp match_link(_kind, _raw, _report_id),
    do: {:error, "linked_report_id is only for match links"}

  # Text -------------------------------------------------------------------

  defp one_of(value, field, allowed) do
    if value in allowed,
      do: {:ok, value},
      else: {:error, field <> " must be one of: " <> Enum.join(allowed, ", ")}
  end

  # Blank optional text counts as absent.
  defp optional_text(nil, _field), do: {:ok, nil}

  defp optional_text(raw, field) do
    if String.valid?(raw) and Validation.trim(raw) == "" and field != "contact_info",
      do: {:ok, nil},
      else: text(raw, field)
  end

  # Trimmed text within its column's bounds, counted in code points like
  # PostgreSQL's `char_length`. NUL and other control characters are refused
  # (PostgreSQL rejects NUL), as are the invisible characters that reorder
  # the text around them and can disguise a phone number or a link.
  defp text(raw, field) do
    {min, max} = Map.fetch!(@text_limits, field)

    with true <- String.valid?(raw),
         value = raw |> String.replace("\r\n", "\n") |> Validation.trim(),
         false <- Regex.match?(forbidden(field), value) do
      case length(String.codepoints(value)) do
        size when size >= min and size <= max -> {:ok, value}
        0 -> {:error, field <> " must not be empty"}
        _ -> {:error, "#{field} must be #{min} to #{max} characters long"}
      end
    else
      _ -> {:error, field <> " must not contain control characters"}
    end
  end

  defp forbidden(field) when field in @multiline,
    do: ~r/[\x{0}-\x{9}\x{B}-\x{1F}\x{7F}-\x{9F}\x{202A}-\x{202E}\x{2066}-\x{2069}]/u

  defp forbidden(_field),
    do: ~r/[\x{0}-\x{1F}\x{7F}-\x{9F}\x{202A}-\x{202E}\x{2066}-\x{2069}]/u

  # Query parameters -------------------------------------------------------

  @doc """
  Parse `kind` (`lost` or `found`; both by default), `status` (`active`, the
  default, or `reunited`), `limit` and at most one spatial filter
  (`InternetOfDogs.Domain.QueryParams.parse_area/1`).
  """
  @spec parse_query(QueryParams.params()) :: {:ok, reports_query()} | {:error, String.t()}
  def parse_query(params) do
    with {:ok, kind} <- query_kind(List.keyfind(params, "kind", 0)),
         {:ok, status} <- query_status(List.keyfind(params, "status", 0)),
         {:ok, limit} <- QueryParams.parse_limit(params, @default_limit, @max_limit),
         {:ok, area} <- QueryParams.parse_area(params) do
      {:ok, %{kind: kind, status: status, limit: limit, area: area}}
    end
  end

  defp query_kind(nil), do: {:ok, nil}
  defp query_kind({_key, raw}), do: kind_from_string(raw)

  defp query_status(nil), do: {:ok, :active}
  defp query_status({_key, "active"}), do: {:ok, :active}
  defp query_status({_key, "reunited"}), do: {:ok, :reunited}
  defp query_status(_other), do: {:error, "status must be one of: active, reunited"}

  # JSON -------------------------------------------------------------------

  @doc """
  A report as the listing and the live events show it: no contact details,
  no owner, no flags.
  """
  @spec summary_to_json(t()) :: Jason.OrderedObject.t()
  def summary_to_json(report), do: Jason.OrderedObject.new(summary_fields(report, false))

  @doc """
  A report with its contact details and its updates, oldest first. A report
  that ended (`reunited` or `expired`) keeps its contact details for whoever
  manages it (`can_manage`) only.
  """
  @spec detail_to_json(t(), [update()], boolean()) :: Jason.OrderedObject.t()
  def detail_to_json(report, updates, can_manage) do
    show_contact = report.status == :active or can_manage

    Jason.OrderedObject.new(
      summary_fields(report, can_manage) ++
        [
          {"contact_name", if(show_contact, do: report.contact_name)},
          {"contact_info", if(show_contact, do: report.contact_info)},
          {"can_manage", can_manage},
          {"updates", Enum.map(updates, &update_to_json/1)}
        ]
    )
  end

  @doc "A report as platform admins see it, with who posted it and how often it was flagged."
  @spec admin_to_json(map()) :: Jason.OrderedObject.t()
  def admin_to_json(report) do
    Jason.OrderedObject.new(
      summary_fields(report, true) ++
        [
          {"contact_name", report.contact_name},
          {"contact_info", report.contact_info},
          {"flag_count", report.flag_count},
          {"owner_id", report.owner_id},
          {"owner_email", report.owner_email}
        ]
    )
  end

  defp summary_fields(report, show_link) do
    linked_pet_id = if show_link or report.linked_pet_public, do: report.linked_device_id

    [
      {"id", report.id},
      {"kind", kind_to_string(report.kind)},
      {"status", status_to_string(report.status)},
      {"pet_name", report.pet_name},
      {"size", report.size},
      {"colors", report.colors},
      {"breed", report.breed},
      {"has_collar", report.has_collar},
      {"custody_state", report.custody_state},
      {"description", report.description},
      {"latitude", report.latitude},
      {"longitude", report.longitude},
      {"location_note", report.location_note},
      {"observed_at", Time.to_rfc3339(report.observed_at)},
      {"created_at", Time.to_rfc3339(report.created_at)},
      {"updated_at", Time.to_rfc3339(report.updated_at)},
      {"expires_at", Time.to_rfc3339(report.expires_at)},
      {"linked_pet_id", linked_pet_id},
      {"photos", Enum.map(report.photos, &photo_to_json(report.id, &1))},
      {"update_count", report.update_count}
    ]
  end

  defp photo_to_json(report_id, photo) do
    Jason.OrderedObject.new([
      {"id", photo.id},
      {"content_type", photo.content_type},
      {"url", "/api/v1/community/reports/" <> report_id <> "/photos/" <> photo.id}
    ])
  end

  @spec update_to_json(update()) :: Jason.OrderedObject.t()
  def update_to_json(update) do
    Jason.OrderedObject.new([
      {"id", update.id},
      {"kind", update_kind_to_string(update.kind)},
      {"author_name", update.author_name},
      {"body", update.body},
      {"latitude", update.latitude},
      {"longitude", update.longitude},
      {"observed_at", update.observed_at && Time.to_rfc3339(update.observed_at)},
      {"created_at", Time.to_rfc3339(update.created_at)},
      {"linked_report", update.linked_report && linked_report_to_json(update.linked_report)}
    ])
  end

  defp linked_report_to_json(linked) do
    Jason.OrderedObject.new([
      {"id", linked.id},
      {"kind", kind_to_string(linked.kind)},
      {"status", status_to_string(linked.status)},
      {"pet_name", linked.pet_name}
    ])
  end

  @doc """
  A pet reported lost with its collar, as visitors without an account see
  it: its published position (`devices.community_*`) and its name. Unlike
  the map of signed-in owners, it leaves out the owner's handle.
  """
  @spec lost_pet_to_json(Community.pet()) :: Jason.OrderedObject.t()
  def lost_pet_to_json(pet) do
    Jason.OrderedObject.new([
      {"pet_id", pet.pet_id},
      {"name", pet.name},
      {"latitude", pet.latitude},
      {"longitude", pet.longitude},
      {"is_approximate", pet.is_approximate},
      {"approximate_radius_m", pet.approximate_radius_m},
      {"recorded_at", Time.to_rfc3339(pet.recorded_at)}
    ])
  end
end
