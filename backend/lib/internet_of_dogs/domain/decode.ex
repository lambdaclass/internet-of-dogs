defmodule InternetOfDogs.Domain.Decode do
  @moduledoc """
  Type-checked access to decoded JSON values, reporting the first problem the
  way the original Gleam backend's `gleam/dynamic/decode` decoders do, so `400`
  messages are identical (see `describe/1`).

  An error is `{expected, found, path}`: `expected` and `found` are Gleam type
  names (`"Float"`, `"Int"`, `"String"`, `"Bool"`, `"Nil"`, `"List"`,
  `"Dict"`), `found` is `"Nothing"` for a missing field and `"OutOfRange"`
  for an integer too large to be a float, and `path` lists the object keys
  and array indexes leading to the value (`["points", "0", "latitude"]`).
  """

  # The largest magnitude `:erlang.float/1` is given: it raises on an integer
  # beyond the float range, and JSON integers have no size limit.
  @max_float_integer trunc(1.7976931348623157e308)

  @type error :: {String.t(), String.t(), [String.t()]}
  @type result(value) :: {:ok, value} | {:error, error()}

  @doc "The Gleam type name of a decoded JSON value."
  @spec classify(term()) :: String.t()
  def classify(nil), do: "Nil"
  def classify(value) when is_boolean(value), do: "Bool"
  def classify(value) when is_binary(value), do: "String"
  def classify(value) when is_integer(value), do: "Int"
  def classify(value) when is_float(value), do: "Float"
  def classify(value) when is_list(value), do: "List"
  def classify(value) when is_map(value), do: "Dict"
  def classify(_), do: "Unknown"

  @doc "A required field decoded with `inner`."
  @spec field(term(), String.t(), (term() -> result(v))) :: result(v) when v: var
  def field(data, name, inner) when is_map(data) do
    case Map.fetch(data, name) do
      {:ok, value} -> value |> inner.() |> prefix(name)
      :error -> {:error, {"Field", "Nothing", [name]}}
    end
  end

  def field(data, _name, _inner), do: {:error, {"Dict", classify(data), []}}

  @doc """
  A required nested field (`decode.subfield`/`decode.at`): each key of `path`
  must be present, in an object; the first one missing is reported
  (`Missing required field: keys`), as is the first value that is not an
  object (`Invalid field keys: expected object, got string`).
  """
  @spec subfield(term(), [String.t()], (term() -> result(v))) :: result(v) when v: var
  def subfield(data, [], inner), do: inner.(data)

  def subfield(data, [name | rest], inner) when is_map(data) do
    case Map.fetch(data, name) do
      {:ok, value} -> value |> subfield(rest, inner) |> prefix(name)
      :error -> {:error, {"Field", "Nothing", [name]}}
    end
  end

  def subfield(data, _path, _inner), do: {:error, {"Dict", classify(data), []}}

  @doc "A field that may be absent (`default`); when present it must decode."
  @spec optional_field(term(), String.t(), v, (term() -> result(v))) :: result(v) when v: var
  def optional_field(data, name, default, inner) when is_map(data) do
    case Map.fetch(data, name) do
      {:ok, value} -> value |> inner.() |> prefix(name)
      :error -> {:ok, default}
    end
  end

  def optional_field(data, _name, _default, _inner), do: {:error, {"Dict", classify(data), []}}

  @doc "`null` decodes to `nil`; anything else must decode with `inner`."
  @spec optional((term() -> result(v))) :: (term() -> result(v | nil)) when v: var
  def optional(inner) do
    fn
      nil -> {:ok, nil}
      value -> inner.(value)
    end
  end

  @doc "A field that may be absent or `null` (both `nil`)."
  @spec nullable_field(term(), String.t(), (term() -> result(v))) :: result(v | nil) when v: var
  def nullable_field(data, name, inner), do: optional_field(data, name, nil, optional(inner))

  @doc "A field that may be absent (`nil`) but, when present, must decode (`null` is rejected)."
  @spec present_field(term(), String.t(), (term() -> result(v))) :: result(v | nil) when v: var
  def present_field(data, name, inner), do: optional_field(data, name, nil, inner)

  @doc """
  A list whose items all decode with `inner`. The first failing item stops
  decoding and its errors are prefixed with its index.
  """
  @spec list((term() -> result(v))) :: (term() -> result([v])) when v: var
  def list(inner) do
    fn
      items when is_list(items) -> decode_items(items, inner, 0, [])
      other -> {:error, {"List", classify(other), []}}
    end
  end

  defp decode_items([], _inner, _index, acc), do: {:ok, Enum.reverse(acc)}

  defp decode_items([item | rest], inner, index, acc) do
    case inner.(item) do
      {:ok, value} -> decode_items(rest, inner, index + 1, [value | acc])
      {:error, _} = error -> prefix(error, Integer.to_string(index))
    end
  end

  @spec string(term()) :: result(String.t())
  def string(value) when is_binary(value), do: {:ok, value}
  def string(value), do: {:error, {"String", classify(value), []}}

  @spec int(term()) :: result(integer())
  def int(value) when is_integer(value), do: {:ok, value}
  def int(value), do: {:error, {"Int", classify(value), []}}

  @spec bool(term()) :: result(boolean())
  def bool(value) when is_boolean(value), do: {:ok, value}
  def bool(value), do: {:error, {"Bool", classify(value), []}}

  @doc """
  A JSON number as a float, accepting integer (`150`) and decimal (`150.0`)
  notation (`validation.number_decoder` in Gleam). JSON cannot express NaN or
  infinities, and an integer beyond the float range is an error
  (`"OutOfRange"`), so the result is always finite.
  """
  @spec number(term()) :: result(float())
  def number(value) when is_float(value), do: {:ok, value}

  def number(value) when is_integer(value) and abs(value) <= @max_float_integer,
    do: {:ok, :erlang.float(value)}

  def number(value) when is_integer(value), do: {:error, {"Float", "OutOfRange", []}}
  def number(value), do: {:error, {"Float", classify(value), []}}

  @doc "The sorted keys of a JSON object."
  @spec object_keys(term()) :: result([String.t()])
  def object_keys(value) when is_map(value), do: {:ok, value |> Map.keys() |> Enum.sort()}
  def object_keys(value), do: {:error, {"Dict", classify(value), []}}

  defp prefix({:ok, _} = ok, _key), do: ok

  defp prefix({:error, {expected, found, path}}, key),
    do: {:error, {expected, found, [key | path]}}

  @doc """
  A short message for API clients, `web.describe_decode_errors` in Gleam:

  - `Request body must be a JSON object` when the body itself has the wrong type;
  - `Missing required field: points.0.latitude`;
  - `Invalid field latitude: expected number, got string`;
  - `Invalid field latitude: expected number, got a number out of range`.
  """
  @spec describe(error()) :: String.t()
  def describe({_expected, _found, []}), do: "Request body must be a JSON object"

  def describe({_expected, "Nothing", path}),
    do: "Missing required field: " <> Enum.join(path, ".")

  def describe({expected, found, path}) do
    "Invalid field " <>
      Enum.join(path, ".") <>
      ": expected " <> describe_type(expected) <> ", got " <> describe_type(found)
  end

  defp describe_type("Float"), do: "number"
  defp describe_type("Int"), do: "integer"
  defp describe_type("String"), do: "string"
  defp describe_type("Bool"), do: "boolean"
  defp describe_type("Nil"), do: "null"
  defp describe_type("List"), do: "array"
  defp describe_type("Dict"), do: "object"
  defp describe_type("OutOfRange"), do: "a number out of range"
  defp describe_type(other), do: other
end
