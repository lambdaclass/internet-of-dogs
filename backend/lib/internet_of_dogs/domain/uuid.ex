defmodule InternetOfDogs.Domain.Uuid do
  @moduledoc """
  Validated, canonical (lowercase, hyphenated `8-4-4-4-12`) UUID strings.
  """

  @type t :: String.t()

  @canonical ~r/\A[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\z/

  @doc """
  Parse a UUID in `8-4-4-4-12` hexadecimal form. Upper-case input is accepted
  and normalised to lowercase.
  """
  @spec parse(term()) :: {:ok, t()} | :error
  def parse(input) when is_binary(input) do
    lowered = :string.lowercase(input)
    if Regex.match?(@canonical, lowered), do: {:ok, lowered}, else: :error
  end

  def parse(_), do: :error
end
