defmodule PetTracker.Domain.Password do
  @moduledoc """
  Owner password hashing with PBKDF2-HMAC-SHA256, a port of the Gleam
  backend's `pet_tracker/domain/password.gleam`.

  Hashes are stored as PHC strings:

      $pbkdf2-sha256$i=600000$<salt>$<hash>

  where `<salt>` (16 random bytes) and `<hash>` (32 bytes) use the standard
  base64 alphabet without padding. The work factor is part of the string, so
  it can be raised later without invalidating existing hashes.

  PBKDF2 comes from OTP's own `crypto` application
  (`:crypto.pbkdf2_hmac/5`), so no extra native dependency is needed.
  """

  alias PetTracker.Domain.Validation

  # OWASP's 2023 recommendation for PBKDF2-HMAC-SHA256.
  @default_iterations 600_000
  @min_bytes 8
  @max_bytes 128
  @salt_bytes 16
  @hash_bytes 32
  @scheme "pbkdf2-sha256"
  # Stored hashes with a work factor outside 1..@max_iterations are treated
  # as corrupt, so a tampered row cannot make verification arbitrarily slow.
  @max_iterations 10_000_000

  @doc "OWASP's 2023 recommendation for PBKDF2-HMAC-SHA256."
  @spec default_iterations() :: pos_integer()
  def default_iterations, do: @default_iterations

  @doc """
  The shortest accepted password, in UTF-8 bytes.
  """
  @spec min_bytes() :: pos_integer()
  def min_bytes, do: @min_bytes

  @doc """
  The longest accepted password, in UTF-8 bytes. The bound keeps a single
  login request cheap to reject.
  """
  @spec max_bytes() :: pos_integer()
  def max_bytes, do: @max_bytes

  @doc """
  Check the password length rules (`min_bytes/0` to `max_bytes/0` UTF-8
  bytes). The password itself is returned unchanged: passwords are never
  trimmed or normalised.
  """
  @spec validate(String.t()) :: {:ok, String.t()} | {:error, String.t()}
  def validate(password) do
    size = byte_size(password)

    if size >= @min_bytes and size <= @max_bytes,
      do: {:ok, password},
      else: {:error, "password must be between #{@min_bytes} and #{@max_bytes} bytes long"}
  end

  @doc "Hash a password with the default work factor and a fresh random salt."
  @spec hash(String.t()) :: String.t()
  def hash(password), do: hash_with_iterations(password, @default_iterations)

  @doc """
  Hash a password with an explicit work factor. Only tests should use a
  value other than `default_iterations/0`.
  """
  @spec hash_with_iterations(String.t(), pos_integer()) :: String.t()
  def hash_with_iterations(password, iterations) do
    salt = :crypto.strong_rand_bytes(@salt_bytes)
    derived = derive_key(password, salt, iterations, @hash_bytes)
    encode(iterations, salt, derived)
  end

  @doc """
  Check a password against a stored PHC string, in constant time with
  respect to the derived key. Malformed hashes never match.
  """
  @spec verify(String.t(), String.t()) :: boolean()
  def verify(password, stored) do
    case decode(stored) do
      {:ok, {iterations, salt, expected}} ->
        password
        |> derive_key(salt, iterations, byte_size(expected))
        |> Plug.Crypto.secure_compare(expected)

      :error ->
        false
    end
  end

  @doc """
  Spend the same time as `verify/2` on a real hash, without any hash. Login
  calls it for unknown emails so response times do not reveal whether an
  account exists.
  """
  @spec dummy_verify(String.t()) :: :ok
  def dummy_verify(password) do
    _ = derive_key(password, "pet-tracker-salt", @default_iterations, @hash_bytes)
    :ok
  end

  defp encode(iterations, salt, derived) do
    "$" <>
      @scheme <>
      "$i=" <>
      Integer.to_string(iterations) <>
      "$" <> Base.encode64(salt, padding: false) <> "$" <> Base.encode64(derived, padding: false)
  end

  # Parse a PHC string into its work factor, salt and derived key. Gleam's
  # `string.split` is Erlang's grapheme-aware `string:split/3`.
  defp decode(stored) do
    case :string.split(stored, "$", :all) do
      ["", @scheme, "i=" <> raw_iterations, raw_salt, raw_hash] ->
        with {:ok, iterations} <- Validation.parse_int(raw_iterations),
             {:ok, salt} <- base64_decode(raw_salt),
             {:ok, expected} <- base64_decode(raw_hash),
             true <-
               iterations >= 1 and iterations <= @max_iterations and byte_size(salt) > 0 and
                 byte_size(expected) > 0 do
          {:ok, {iterations, salt, expected}}
        else
          _ -> :error
        end

      _ ->
        :error
    end
  end

  # Decode unpadded standard base64, rejecting padded or empty input so each
  # hash has exactly one valid spelling. The rest is Gleam's
  # `bit_array.base64_decode` on Erlang, step for step: pad to a multiple of
  # four bytes and hand the result to `base64:decode/1` (which, unlike
  # `Base.decode64/2`, skips embedded whitespace).
  defp base64_decode(raw) do
    if raw != "" and :string.find(raw, "=") == :nomatch do
      padded =
        case rem(byte_size(raw), 4) do
          0 -> raw
          n -> raw <> String.duplicate("=", 4 - n)
        end

      try do
        {:ok, :base64.decode(padded)}
      rescue
        _ -> :error
      end
    else
      :error
    end
  end

  defp derive_key(password, salt, iterations, length),
    do: :crypto.pbkdf2_hmac(:sha256, password, salt, iterations, length)
end
