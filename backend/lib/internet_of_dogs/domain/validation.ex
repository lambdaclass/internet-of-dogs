defmodule InternetOfDogs.Domain.Validation do
  @moduledoc """
  Small validators shared by request payloads. Every validator returns
  `{:error, message}` with a human-readable message that is safe to return to
  API clients.
  """

  alias InternetOfDogs.Domain.Time

  @doc "Trim surrounding whitespace and require the result to be non-empty."
  @spec non_empty(String.t(), String.t()) :: {:ok, String.t()} | {:error, String.t()}
  def non_empty(value, field) do
    case trim(value) do
      "" -> {:error, field <> " must not be empty"}
      trimmed -> {:ok, trimmed}
    end
  end

  @spec latitude(float(), String.t()) :: {:ok, float()} | {:error, String.t()}
  def latitude(value, field), do: float_in_range(value, field, -90.0, 90.0)

  @spec longitude(float(), String.t()) :: {:ok, float()} | {:error, String.t()}
  def longitude(value, field), do: float_in_range(value, field, -180.0, 180.0)

  @spec float_in_range(float(), String.t(), float(), float()) ::
          {:ok, float()} | {:error, String.t()}
  def float_in_range(value, field, min, max) do
    if value >= min and value <= max,
      do: {:ok, value},
      else:
        {:error,
         field <> " must be between " <> float_to_string(min) <> " and " <> float_to_string(max)}
  end

  @spec int_in_range(integer(), String.t(), integer(), integer()) ::
          {:ok, integer()} | {:error, String.t()}
  def int_in_range(value, field, min, max) do
    if value >= min and value <= max,
      do: {:ok, value},
      else: {:error, "#{field} must be between #{min} and #{max}"}
  end

  @doc "An optional float that, when present, must be zero or positive."
  @spec optional_non_negative(float() | nil, String.t()) ::
          {:ok, float() | nil} | {:error, String.t()}
  def optional_non_negative(value, field) when is_float(value) and value < 0.0,
    do: {:error, field <> " must be greater than or equal to 0"}

  def optional_non_negative(value, _field), do: {:ok, value}

  @doc "An optional integer that, when present, must be within bounds."
  @spec optional_int_in_range(integer() | nil, String.t(), integer(), integer()) ::
          {:ok, integer() | nil} | {:error, String.t()}
  def optional_int_in_range(nil, _field, _min, _max), do: {:ok, nil}
  def optional_int_in_range(value, field, min, max), do: int_in_range(value, field, min, max)

  @doc """
  Parse an RFC 3339 timestamp that includes a timezone designator, such as
  `2026-01-01T12:00:00Z` or `2026-01-01T09:00:00-03:00`.
  """
  @spec rfc3339(String.t(), String.t()) :: {:ok, Time.t()} | {:error, String.t()}
  def rfc3339(value, field) do
    case Time.parse_rfc3339(value) do
      {:ok, parsed} ->
        {:ok, parsed}

      :error ->
        {:error,
         field <> " must be an RFC 3339 timestamp with timezone, e.g. 2026-01-01T12:00:00Z"}
    end
  end

  @doc """
  Shared by every partial-update endpoint: every key must be editable or
  read-only, and at least one editable key must be present.
  """
  @spec check_patch_fields([String.t()], [String.t()], [String.t()]) :: :ok | {:error, String.t()}
  def check_patch_fields(fields, editable, read_only) do
    unknown = Enum.find(fields, &(&1 not in editable and &1 not in read_only))

    cond do
      unknown != nil ->
        {:error,
         "Unknown field: " <> unknown <> " (allowed: " <> Enum.join(editable, ", ") <> ")"}

      not Enum.any?(fields, &(&1 in editable)) ->
        {:error, "Request body must include at least one of: " <> Enum.join(editable, ", ")}

      true ->
        :ok
    end
  end

  @doc "`gleam/float.to_string`: the shortest representation that round-trips."
  @spec float_to_string(float()) :: String.t()
  def float_to_string(value) when is_float(value), do: :erlang.float_to_binary(value, [:short])

  @doc "`gleam/float.to_precision`: round half away from zero to `digits` decimals."
  @spec to_precision(float(), pos_integer()) :: float()
  def to_precision(value, digits) when digits > 0 do
    factor = :math.pow(10.0, digits)
    :erlang.float(round(value * factor)) / factor
  end

  @doc "`gleam/string.trim`: Erlang's `string:trim/2` on both ends."
  @spec trim(String.t()) :: String.t()
  def trim(value), do: value |> :string.trim(:leading) |> :string.trim(:trailing)

  @doc "`gleam/int.parse`: `binary_to_integer/1`, an optional sign and digits only."
  @spec parse_int(String.t()) :: {:ok, integer()} | :error
  def parse_int(value) do
    {:ok, :erlang.binary_to_integer(value)}
  rescue
    ArgumentError -> :error
  end
end
