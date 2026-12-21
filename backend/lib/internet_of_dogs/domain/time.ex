defmodule InternetOfDogs.Domain.Time do
  @moduledoc """
  Timestamps, RFC 3339 parsing and UTC formatting.

  A timestamp is an integer number of nanoseconds since the Unix epoch, the
  resolution of `gleam/time/timestamp` in the original Gleam backend. Values
  read from PostgreSQL (`timestamptz`, microsecond resolution) are converted at the
  database boundary with `from_datetime/1` and `to_datetime/1`.

  `parse_rfc3339/1` accepts exactly what `timestamp.parse_rfc3339` (gleam_time
  1.12) accepts, and `to_rfc3339/1` renders exactly what
  `timestamp.to_rfc3339(_, calendar.utc_offset)` renders.
  """

  @type t :: integer()

  @nanos_per_second 1_000_000_000
  # Seconds from 0000-01-01T00:00:00Z (proleptic Gregorian) to the Unix epoch.
  @unix_epoch_gregorian_seconds 62_167_219_200

  @doc """
  The current system time: Erlang system time (`erlang:system_time/1`), the
  clock `timestamp.system_time()` reads, rather than the raw OS clock.
  """
  @spec now() :: t()
  def now, do: System.system_time(:nanosecond)

  @spec from_unix_seconds(integer()) :: t()
  def from_unix_seconds(seconds), do: seconds * @nanos_per_second

  @doc "Whole seconds since the Unix epoch, rounded down."
  @spec to_unix_seconds(t()) :: integer()
  def to_unix_seconds(timestamp), do: Integer.floor_div(timestamp, @nanos_per_second)

  @spec add_minutes(t(), integer()) :: t()
  def add_minutes(timestamp, minutes), do: timestamp + minutes * 60 * @nanos_per_second

  @doc "Drop the sub-microsecond part, the resolution of `timestamptz`."
  @spec truncate_to_microseconds(t()) :: t()
  def truncate_to_microseconds(timestamp), do: Integer.floor_div(timestamp, 1000) * 1000

  @doc """
  The `DateTime` sent to PostgreSQL for a timestamp, truncated to microseconds
  like the Gleam driver (`pog.timestamp`).
  """
  @spec to_datetime(t()) :: DateTime.t()
  def to_datetime(timestamp),
    do: DateTime.from_unix!(Integer.floor_div(timestamp, 1000), :microsecond)

  @spec from_datetime(DateTime.t()) :: t()
  def from_datetime(%DateTime{} = datetime), do: DateTime.to_unix(datetime, :nanosecond)

  # Formatting -------------------------------------------------------------

  @doc """
  Format a timestamp as RFC 3339 in UTC, e.g. `2026-01-01T12:00:00Z`. A
  non-zero fraction is shown without trailing zeros (`...:00.5Z`).
  """
  @spec to_rfc3339(t()) :: String.t()
  def to_rfc3339(timestamp) do
    seconds = Integer.floor_div(timestamp, @nanos_per_second)
    nanoseconds = Integer.mod(timestamp, @nanos_per_second)

    {{year, month, day}, {hours, minutes, secs}} =
      :calendar.gregorian_seconds_to_datetime(seconds + @unix_epoch_gregorian_seconds)

    pad(year, 4) <>
      "-" <>
      pad(month, 2) <>
      "-" <>
      pad(day, 2) <>
      "T" <>
      pad(hours, 2) <>
      ":" <>
      pad(minutes, 2) <> ":" <> pad(secs, 2) <> fraction(nanoseconds) <> "Z"
  end

  defp fraction(0), do: ""

  defp fraction(nanoseconds) do
    "." <> (nanoseconds |> pad(9) |> String.trim_trailing("0"))
  end

  defp pad(value, width), do: value |> Integer.to_string() |> String.pad_leading(width, "0")

  # Parsing ----------------------------------------------------------------

  @doc """
  Parse an RFC 3339 timestamp with a timezone designator: `Z`/`z` or a
  numeric `+hh:mm`/`-hh:mm` offset. The date/time separator may be `T`, `t`
  or a space; fractions beyond nanoseconds are truncated; second `60` (leap
  second) is accepted and rolls over into the next minute.
  """
  @spec parse_rfc3339(String.t()) :: {:ok, t()} | :error
  def parse_rfc3339(input) when is_binary(input) do
    with {:ok, year, rest} <- digits(input, 4),
         {:ok, rest} <- accept(rest, ?-),
         {:ok, month, rest} <- ranged(rest, 1, 12),
         {:ok, rest} <- accept(rest, ?-),
         {:ok, day, rest} <- digits(rest, 2),
         true <- day >= 1 and day <= days_in_month(year, month),
         {:ok, rest} <- separator(rest),
         {:ok, hours, rest} <- ranged(rest, 0, 23),
         {:ok, rest} <- accept(rest, ?:),
         {:ok, minutes, rest} <- ranged(rest, 0, 59),
         {:ok, rest} <- accept(rest, ?:),
         {:ok, seconds, rest} <- ranged(rest, 0, 60),
         {:ok, nanoseconds, rest} <- second_fraction(rest),
         {:ok, offset_seconds, ""} <- offset(rest) do
      gregorian_seconds =
        :calendar.date_to_gregorian_days(year, month, day) * 86_400 + hours * 3600 +
          minutes * 60 + seconds

      unix_seconds = gregorian_seconds - @unix_epoch_gregorian_seconds - offset_seconds
      {:ok, unix_seconds * @nanos_per_second + nanoseconds}
    else
      _ -> :error
    end
  end

  def parse_rfc3339(_), do: :error

  defp digits(bytes, count) when byte_size(bytes) >= count do
    <<digits::binary-size(^count), rest::binary>> = bytes

    if all_digits?(digits),
      do: {:ok, :erlang.binary_to_integer(digits), rest},
      else: :error
  end

  defp digits(_bytes, _count), do: :error

  defp all_digits?(<<>>), do: true
  defp all_digits?(<<byte, rest::binary>>) when byte in ?0..?9, do: all_digits?(rest)
  defp all_digits?(_), do: false

  defp ranged(bytes, min, max) do
    case digits(bytes, 2) do
      {:ok, value, rest} when value >= min and value <= max -> {:ok, value, rest}
      _ -> :error
    end
  end

  defp accept(<<byte, rest::binary>>, byte), do: {:ok, rest}
  defp accept(_bytes, _byte), do: :error

  defp separator(<<byte, rest::binary>>) when byte in [?T, ?t, ?\s], do: {:ok, rest}
  defp separator(_), do: :error

  defp days_in_month(_year, month) when month in [1, 3, 5, 7, 8, 10, 12], do: 31
  defp days_in_month(_year, month) when month in [4, 6, 9, 11], do: 30

  defp days_in_month(year, 2) do
    if rem(year, 4) == 0 and (rem(year, 100) != 0 or rem(year, 400) == 0), do: 29, else: 28
  end

  defp second_fraction(<<?., digit, rest::binary>>) when digit in ?0..?9,
    do: fraction_digits(<<digit, rest::binary>>, 0, @nanos_per_second)

  defp second_fraction(<<?., _::binary>>), do: :error
  defp second_fraction(rest), do: {:ok, 0, rest}

  defp fraction_digits(<<digit, rest::binary>>, acc, power) when digit in ?0..?9 do
    power = div(power, 10)

    if power < 1,
      do: fraction_digits(rest, acc, power),
      else: fraction_digits(rest, acc + (digit - ?0) * power, power)
  end

  defp fraction_digits(rest, acc, _power), do: {:ok, acc, rest}

  defp offset(<<z, rest::binary>>) when z in [?Z, ?z], do: {:ok, 0, rest}

  defp offset(<<sign, rest::binary>>) when sign in [?+, ?-] do
    with {:ok, hours, rest} <- ranged(rest, 0, 23),
         {:ok, rest} <- accept(rest, ?:),
         {:ok, minutes, rest} <- ranged(rest, 0, 59) do
      seconds = hours * 3600 + minutes * 60
      {:ok, if(sign == ?-, do: -seconds, else: seconds), rest}
    end
  end

  defp offset(_), do: :error
end
