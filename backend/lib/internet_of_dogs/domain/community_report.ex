defmodule InternetOfDogs.Domain.CommunityReport do
  @moduledoc """
  Community reports: dogs that somebody lost or found and that wear no
  collar of this platform, at the place the reporter picked on the map.

  A report is on the community map while it is open and has not expired.
  Everybody signed in can read it; only its reporter can resolve it. The
  reporter is shown by their optional public handle alone: `to_json/2` never
  includes the reporter's id or email.

  Lengths are counted in Unicode code points, like PostgreSQL's
  `char_length`.
  """

  alias InternetOfDogs.Domain.{Decode, Time, Uuid, Validation}

  @max_pet_name_length 80
  @max_description_length 500
  @max_contact_note_length 160
  @default_ttl_hours 168
  @max_ttl_hours 336

  @typedoc "Whether the reporter misses the dog (`:lost`) or came across it (`:found`)."
  @type kind :: :lost | :found

  @type status :: :open | :resolved

  @typedoc """
  A stored report. `reporter_handle` is the reporter's current
  `owners.community_handle`, `nil` when they have not set one.
  `expires_at` may be in the past while `status` is still `:open`.
  """
  @type t :: %{
          id: Uuid.t(),
          reporter_id: Uuid.t(),
          reporter_handle: String.t() | nil,
          kind: kind(),
          pet_name: String.t() | nil,
          description: String.t(),
          contact_note: String.t() | nil,
          latitude: float(),
          longitude: float(),
          status: status(),
          expires_at: Time.t(),
          created_at: Time.t(),
          resolved_at: Time.t() | nil
        }

  @typedoc "The raw body of `POST /api/v1/community/reports`, before validation."
  @type request :: %{
          kind: String.t(),
          pet_name: String.t() | nil,
          description: String.t(),
          contact_note: String.t() | nil,
          latitude: float(),
          longitude: float(),
          ttl_hours: integer() | nil
        }

  @typedoc "A validated request: texts trimmed, blank optional ones `nil`."
  @type new_report :: %{
          kind: kind(),
          pet_name: String.t() | nil,
          description: String.t(),
          contact_note: String.t() | nil,
          latitude: float(),
          longitude: float(),
          ttl_hours: pos_integer()
        }

  @doc "The value stored in `community_reports.kind` and sent over the API."
  @spec kind_to_string(kind()) :: String.t()
  def kind_to_string(:lost), do: "lost"
  def kind_to_string(:found), do: "found"

  @spec kind_from_string(term()) :: {:ok, kind()} | {:error, String.t()}
  def kind_from_string("lost"), do: {:ok, :lost}
  def kind_from_string("found"), do: {:ok, :found}
  def kind_from_string(_), do: {:error, "kind must be one of: lost, found"}

  @doc "The value stored in `community_reports.status` and sent over the API."
  @spec status_to_string(status()) :: String.t()
  def status_to_string(:open), do: "open"
  def status_to_string(:resolved), do: "resolved"

  @spec status_from_string(term()) :: {:ok, status()} | {:error, String.t()}
  def status_from_string("open"), do: {:ok, :open}
  def status_from_string("resolved"), do: {:ok, :resolved}
  def status_from_string(_), do: {:error, "status must be one of: open, resolved"}

  # Requests ---------------------------------------------------------------

  @doc """
  Decode the body of `POST /api/v1/community/reports`. `pet_name` and
  `contact_note` may be absent or `null`; `ttl_hours` may be absent. Other
  keys are ignored, a `reporter_id` in particular: the reporter is always the
  caller.
  """
  @spec decode_request(term()) :: Decode.result(request())
  def decode_request(body) do
    with {:ok, kind} <- Decode.field(body, "kind", &Decode.string/1),
         {:ok, pet_name} <- Decode.nullable_field(body, "pet_name", &Decode.string/1),
         {:ok, description} <- Decode.field(body, "description", &Decode.string/1),
         {:ok, contact_note} <- Decode.nullable_field(body, "contact_note", &Decode.string/1),
         {:ok, latitude} <- Decode.field(body, "latitude", &Decode.number/1),
         {:ok, longitude} <- Decode.field(body, "longitude", &Decode.number/1),
         {:ok, ttl_hours} <- Decode.present_field(body, "ttl_hours", &Decode.int/1) do
      {:ok,
       %{
         kind: kind,
         pet_name: pet_name,
         description: description,
         contact_note: contact_note,
         latitude: latitude,
         longitude: longitude,
         ttl_hours: ttl_hours
       }}
    end
  end

  @doc """
  Validate a decoded request. The report lasts #{@default_ttl_hours} hours
  unless `ttl_hours` says otherwise (1 to #{@max_ttl_hours}).
  """
  @spec validate(request()) :: {:ok, new_report()} | {:error, String.t()}
  def validate(request) do
    with {:ok, kind} <- kind_from_string(request.kind),
         {:ok, pet_name} <- optional_text(request.pet_name, "pet_name", @max_pet_name_length),
         {:ok, description} <- Validation.non_empty(request.description, "description"),
         {:ok, description} <- text(description, "description", @max_description_length),
         {:ok, contact_note} <-
           optional_text(request.contact_note, "contact_note", @max_contact_note_length),
         {:ok, latitude} <- Validation.latitude(request.latitude, "latitude"),
         {:ok, longitude} <- Validation.longitude(request.longitude, "longitude"),
         {:ok, ttl_hours} <- ttl_hours(request.ttl_hours) do
      {:ok,
       %{
         kind: kind,
         pet_name: pet_name,
         description: description,
         contact_note: contact_note,
         latitude: latitude,
         longitude: longitude,
         ttl_hours: ttl_hours
       }}
    end
  end

  defp ttl_hours(nil), do: {:ok, @default_ttl_hours}
  defp ttl_hours(hours), do: Validation.int_in_range(hours, "ttl_hours", 1, @max_ttl_hours)

  # Blank counts as absent.
  defp optional_text(nil, _field, _max), do: {:ok, nil}

  defp optional_text(raw, field, max) do
    case Validation.trim(raw) do
      "" -> {:ok, nil}
      trimmed -> text(trimmed, field, max)
    end
  end

  defp text(value, field, max) do
    cond do
      length(String.to_charlist(value)) > max ->
        {:error, "#{field} must be at most #{max} characters long"}

      # Valid in JSON, but PostgreSQL's `text` cannot store it.
      String.contains?(value, <<0>>) ->
        {:error, field <> " must not contain null characters"}

      true ->
        {:ok, value}
    end
  end

  # JSON -------------------------------------------------------------------

  @doc """
  A report as `viewer_id` sees it, with its keys in a fixed order. `is_mine`
  tells the reporter, and nobody else, whose report it is.
  """
  @spec to_json(t(), Uuid.t()) :: Jason.OrderedObject.t()
  def to_json(report, viewer_id) do
    Jason.OrderedObject.new([
      {"id", report.id},
      {"kind", kind_to_string(report.kind)},
      {"pet_name", report.pet_name},
      {"description", report.description},
      {"contact_note", report.contact_note},
      {"latitude", report.latitude},
      {"longitude", report.longitude},
      {"status", status_to_string(report.status)},
      {"reporter_handle", report.reporter_handle},
      {"is_mine", report.reporter_id == viewer_id},
      {"expires_at", Time.to_rfc3339(report.expires_at)},
      {"created_at", Time.to_rfc3339(report.created_at)},
      {"resolved_at", nullable_time(report.resolved_at)}
    ])
  end

  defp nullable_time(nil), do: nil
  defp nullable_time(timestamp), do: Time.to_rfc3339(timestamp)
end
