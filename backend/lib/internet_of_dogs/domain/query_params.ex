defmodule InternetOfDogs.Domain.QueryParams do
  @moduledoc """
  Parsing and validation of URL query parameters for read endpoints, plus
  `from_query_string/1`, which decodes a raw query string.

  Parameters are a list of `{key, value}` pairs in query string order; when a
  key repeats, the first pair wins.
  """

  alias InternetOfDogs.Domain.{CommunityReport, Decode, Time, Validation}

  @default_history_limit 500
  @max_history_limit 5000
  @default_alerts_limit 50
  @max_alerts_limit 500
  @default_community_limit 200
  @max_community_limit 500
  @max_community_radius_m 100_000.0
  # Both the default and the maximum.
  @max_community_reports_limit 200

  @bounding_box_keys ["min_lat", "max_lat", "min_lng", "max_lng"]
  @circle_keys ["lat", "lng", "radius_m"]

  @type params :: [{String.t(), String.t()}]

  @typedoc """
  A spatial filter for `GET /api/v1/community/pets`, applied to the published
  positions.
  """
  @type area ::
          :anywhere
          | {:bounding_box, min_lat :: float(), max_lat :: float(), min_lng :: float(),
             max_lng :: float()}
          | {:circle, latitude :: float(), longitude :: float(), radius_m :: float()}

  @typedoc "Filters for `GET /api/v1/devices/:id/history`. Both bounds are inclusive."
  @type history_query :: %{from: Time.t() | nil, to: Time.t() | nil, limit: pos_integer()}

  @typedoc """
  Filters for `GET /api/v1/community/pets`. `lost_only` keeps only pets
  reported lost.
  """
  @type community_query :: %{lost_only: boolean(), limit: pos_integer(), area: area()}

  @typedoc """
  Filters for `GET /api/v1/community/reports`. `kind: nil` lists both kinds;
  `area` is never a circle.
  """
  @type community_reports_query :: %{
          kind: CommunityReport.kind() | nil,
          limit: pos_integer(),
          area: area()
        }

  @spec default_history_limit() :: pos_integer()
  def default_history_limit, do: @default_history_limit

  @spec default_alerts_limit() :: pos_integer()
  def default_alerts_limit, do: @default_alerts_limit

  @spec default_community_limit() :: pos_integer()
  def default_community_limit, do: @default_community_limit

  @doc """
  The parameters of a raw (still percent-encoded) query string:
  `uri_string:dissect_query/1` with a key without `=` mapped to an empty
  value. `+` decodes to a space. A malformed query string yields no
  parameters at all.
  """
  @spec from_query_string(binary()) :: params()
  def from_query_string(query_string) do
    case dissect_query(query_string) do
      {:error, _reason, _term} ->
        []

      pairs ->
        Enum.map(pairs, fn
          {key, true} -> {key, ""}
          pair -> pair
        end)
    end
  end

  # `uri_string` raises on a few inputs it should refuse (`&#`, for one), and
  # a query string is whatever the client sent.
  defp dissect_query(query_string) do
    :uri_string.dissect_query(query_string)
  rescue
    _error in [FunctionClauseError, ArgumentError] ->
      {:error, :invalid_query, query_string}
  end

  # History and alerts -----------------------------------------------------

  @doc "Parse `from`, `to` (RFC 3339, inclusive) and `limit`."
  @spec parse_history(params()) :: {:ok, history_query()} | {:error, String.t()}
  def parse_history(params) do
    with {:ok, from} <- optional_timestamp(params, "from"),
         {:ok, to} <- optional_timestamp(params, "to"),
         {:ok, limit} <- limit(params, @default_history_limit, @max_history_limit) do
      if from != nil and to != nil and from > to,
        do: {:error, "from must be earlier than or equal to to"},
        else: {:ok, %{from: from, to: to, limit: limit}}
    end
  end

  @spec parse_alerts_limit(params()) :: {:ok, pos_integer()} | {:error, String.t()}
  def parse_alerts_limit(params), do: limit(params, @default_alerts_limit, @max_alerts_limit)

  # Community map ----------------------------------------------------------

  @doc """
  Parse `lost_only`, `limit`, and at most one spatial filter: a bounding box
  (`min_lat`, `max_lat`, `min_lng`, `max_lng`, all required together) or a
  circle (`lat`, `lng`, `radius_m`, all required together).
  """
  @spec parse_community(params()) :: {:ok, community_query()} | {:error, String.t()}
  def parse_community(params) do
    with {:ok, lost_only} <- lost_only(key_find(params, "lost_only")),
         {:ok, limit} <- limit(params, @default_community_limit, @max_community_limit),
         {:ok, area} <- community_area(params) do
      {:ok, %{lost_only: lost_only, limit: limit, area: area}}
    end
  end

  @doc """
  Parse `kind`, `limit` and an optional bounding box (`min_lat`, `max_lat`,
  `min_lng`, `max_lng`, all required together).
  """
  @spec parse_community_reports(params()) ::
          {:ok, community_reports_query()} | {:error, String.t()}
  def parse_community_reports(params) do
    with {:ok, kind} <- report_kind(key_find(params, "kind")),
         {:ok, limit} <-
           limit(params, @max_community_reports_limit, @max_community_reports_limit),
         {:ok, area} <- reports_area(params) do
      {:ok, %{kind: kind, limit: limit, area: area}}
    end
  end

  defp report_kind(:error), do: {:ok, nil}
  defp report_kind({:ok, raw}), do: CommunityReport.kind_from_string(raw)

  defp reports_area(params) do
    if has_any?(params, @bounding_box_keys), do: bounding_box(params), else: {:ok, :anywhere}
  end

  defp has_any?(params, keys), do: Enum.any?(keys, &List.keymember?(params, &1, 0))

  defp lost_only(:error), do: {:ok, false}
  defp lost_only({:ok, "false"}), do: {:ok, false}
  defp lost_only({:ok, "true"}), do: {:ok, true}
  defp lost_only({:ok, _}), do: {:error, "lost_only must be true or false"}

  defp community_area(params) do
    case {has_any?(params, @bounding_box_keys), has_any?(params, @circle_keys)} do
      {false, false} ->
        {:ok, :anywhere}

      {true, true} ->
        {:error,
         "Use either min_lat, max_lat, min_lng and max_lng, or lat, lng and radius_m, not both"}

      {true, false} ->
        bounding_box(params)

      {false, true} ->
        circle(params)
    end
  end

  defp bounding_box(params) do
    required = fn key, check ->
      with {:ok, value} <- required_number(params, key, @bounding_box_keys),
           do: check.(value, key)
    end

    with {:ok, min_lat} <- required.("min_lat", &Validation.latitude/2),
         {:ok, max_lat} <- required.("max_lat", &Validation.latitude/2),
         {:ok, min_lng} <- required.("min_lng", &Validation.longitude/2),
         {:ok, max_lng} <- required.("max_lng", &Validation.longitude/2) do
      cond do
        min_lat > max_lat -> {:error, "min_lat must be less than or equal to max_lat"}
        min_lng > max_lng -> {:error, "min_lng must be less than or equal to max_lng"}
        true -> {:ok, {:bounding_box, min_lat, max_lat, min_lng, max_lng}}
      end
    end
  end

  defp circle(params) do
    with {:ok, latitude} <- required_number(params, "lat", @circle_keys),
         {:ok, latitude} <- Validation.latitude(latitude, "lat"),
         {:ok, longitude} <- required_number(params, "lng", @circle_keys),
         {:ok, longitude} <- Validation.longitude(longitude, "lng"),
         {:ok, radius_m} <- required_number(params, "radius_m", @circle_keys) do
      if radius_m > 0.0 and radius_m <= @max_community_radius_m,
        do: {:ok, {:circle, latitude, longitude, radius_m}},
        else: {:error, "radius_m must be greater than 0 and at most 100000 metres"}
    end
  end

  # A numeric parameter that is required because another member of `group`
  # is present. Integers and decimals are both accepted: `parse_float/1`
  # first (which needs a decimal point), then `Validation.parse_int/1`. An
  # integer beyond the float range is not a number here, like `1.0e999`.
  defp required_number(params, key, group) do
    case key_find(params, key) do
      :error ->
        {:error, key <> " is required together with " <> describe_group(group)}

      {:ok, raw} ->
        case parse_float(raw) do
          {:ok, value} ->
            {:ok, value}

          :error ->
            with {:ok, integer} <- Validation.parse_int(raw),
                 {:ok, value} <- Decode.number(integer) do
              {:ok, value}
            else
              _ -> {:error, key <> " must be a number"}
            end
        end
    end
  end

  # Parse a float with `binary_to_float/1`.
  defp parse_float(raw) do
    {:ok, :erlang.binary_to_float(raw)}
  rescue
    ArgumentError -> :error
  end

  defp describe_group(group) do
    case Enum.reverse(group) do
      [last | [_ | _] = rest] -> Enum.join(Enum.reverse(rest), ", ") <> " and " <> last
      _ -> Enum.join(group, ", ")
    end
  end

  # Shared -----------------------------------------------------------------

  defp limit(params, default, max) do
    case key_find(params, "limit") do
      :error ->
        {:ok, default}

      {:ok, raw} ->
        case Validation.parse_int(raw) do
          {:ok, value} when value >= 1 and value <= max -> {:ok, value}
          _ -> {:error, "limit must be an integer between 1 and #{max}"}
        end
    end
  end

  defp optional_timestamp(params, key) do
    case key_find(params, key) do
      :error -> {:ok, nil}
      {:ok, raw} -> Validation.rfc3339(raw, key)
    end
  end

  # The value of the first pair with `key`.
  defp key_find(params, key) do
    case List.keyfind(params, key, 0) do
      {_key, value} -> {:ok, value}
      nil -> :error
    end
  end
end
