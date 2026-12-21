defmodule InternetOfDogs.Domain.Sharing do
  @moduledoc """
  Community map sharing settings of a device (`devices.map_visibility` and
  `devices.approximate_location`), edited with
  `PATCH /api/v1/devices/:id/sharing`. Ported from the original Gleam
  backend.
  """

  alias InternetOfDogs.Domain.{Decode, Validation}

  @typedoc """
  Who else may see a device on the community map: every other owner at all
  times (`:community`), nobody else (`:private`), or other owners only while
  the pet is reported lost (`:lost_only`).
  """
  @type visibility :: :community | :private | :lost_only

  @typedoc """
  The raw body of a sharing PATCH. `fields` lists every key of the JSON
  object, so unknown keys can be rejected.
  """
  @type patch_request :: %{
          fields: [String.t()],
          map_visibility: String.t() | nil,
          approximate_location: boolean() | nil
        }

  @typedoc "A validated partial update: `nil` keeps the current value."
  @type patch :: %{map_visibility: visibility() | nil, approximate_location: boolean() | nil}

  @editable_fields ["map_visibility", "approximate_location"]

  @doc "The fields `PATCH /api/v1/devices/:id/sharing` may change."
  @spec editable_fields() :: [String.t()]
  def editable_fields, do: @editable_fields

  @doc "The value stored in `devices.map_visibility` and sent over the API."
  @spec visibility_to_string(visibility()) :: String.t()
  def visibility_to_string(:community), do: "community"
  def visibility_to_string(:private), do: "private"
  def visibility_to_string(:lost_only), do: "lost_only"

  @doc "Parse a visibility string, as stored in `devices.map_visibility` or sent in JSON."
  @spec visibility_from_string(term()) :: {:ok, visibility()} | {:error, String.t()}
  def visibility_from_string("community"), do: {:ok, :community}
  def visibility_from_string("private"), do: {:ok, :private}
  def visibility_from_string("lost_only"), do: {:ok, :lost_only}

  def visibility_from_string(_),
    do: {:error, "map_visibility must be one of: community, private, lost_only"}

  # Partial updates --------------------------------------------------------

  @doc """
  Decode a patch body. A field that is present must have the right type;
  `null` is rejected because neither setting is nullable.
  """
  @spec decode_patch(term()) :: Decode.result(patch_request())
  def decode_patch(body) do
    with {:ok, fields} <- Decode.object_keys(body),
         {:ok, map_visibility} <- Decode.present_field(body, "map_visibility", &Decode.string/1),
         {:ok, approximate_location} <-
           Decode.present_field(body, "approximate_location", &Decode.bool/1) do
      {:ok,
       %{
         fields: fields,
         map_visibility: map_visibility,
         approximate_location: approximate_location
       }}
    end
  end

  @doc "Reject unknown keys and empty patches, and parse `map_visibility`."
  @spec validate_patch(patch_request()) :: {:ok, patch()} | {:error, String.t()}
  def validate_patch(%{fields: fields} = request) do
    with :ok <- Validation.check_patch_fields(fields, @editable_fields, []),
         {:ok, map_visibility} <- parse_optional(request.map_visibility) do
      {:ok, %{map_visibility: map_visibility, approximate_location: request.approximate_location}}
    end
  end

  @doc """
  Parse an optional `map_visibility` string, as sent in a device creation or
  sharing request.
  """
  @spec parse_optional(String.t() | nil) :: {:ok, visibility() | nil} | {:error, String.t()}
  def parse_optional(nil), do: {:ok, nil}
  def parse_optional(raw), do: visibility_from_string(raw)
end
