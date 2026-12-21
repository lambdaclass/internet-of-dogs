defmodule InternetOfDogs.Domain.TelemetryBatch do
  @moduledoc """
  Batched telemetry uploads (`POST /api/v1/telemetry/batch`, section 3.2 of
  `protocol/README.md`).

  The body is an envelope, `{"device_id": ..., "points": [...]}`; a bare JSON
  array is not a batch. A batch is all or nothing at the validation level:
  one invalid point rejects the whole request with `400`, naming its
  zero-based index. Points the backend already holds are skipped individually
  as duplicates at ingestion.
  """

  alias InternetOfDogs.Domain.{Decode, Telemetry, Time, Uuid}

  @max_points 100

  @type request :: %{device_id: String.t(), points: [Telemetry.request()]}
  @type new_batch :: %{device_id: Uuid.t(), points: [Telemetry.new_point()]}

  @doc "Most points one request may carry."
  def max_points, do: @max_points

  @spec decode_request(term()) :: Decode.result(request())
  def decode_request(body) do
    with {:ok, device_id} <- Decode.field(body, "device_id", &Decode.string/1),
         {:ok, points} <-
           Decode.field(
             body,
             "points",
             Decode.list(&Telemetry.decode_point(&1, device_id))
           ) do
      {:ok, %{device_id: device_id, points: points}}
    end
  end

  @doc """
  Validate the device id, the number of points (`1..=100`), and every point
  with the same rules as a single upload. Points keep the order they were
  sent in.
  """
  @spec validate(request(), Time.t()) :: {:ok, new_batch()} | {:error, String.t()}
  def validate(request, now) do
    count = length(request.points)

    with {:ok, device_id} <- Telemetry.parse_device_id(request.device_id),
         :ok <- check_count(count),
         {:ok, points} <- validate_points(request.points, now) do
      {:ok, %{device_id: device_id, points: points}}
    end
  end

  defp check_count(count) when count >= 1 and count <= @max_points, do: :ok

  defp check_count(_count),
    do: {:error, "points must contain between 1 and #{@max_points} items"}

  defp validate_points(points, now) do
    points
    |> Enum.with_index()
    |> Enum.reduce_while({:ok, []}, fn {point, index}, {:ok, acc} ->
      case Telemetry.validate(point, now) do
        {:ok, valid} -> {:cont, {:ok, [valid | acc]}}
        {:error, message} -> {:halt, {:error, "points[#{index}]: " <> message}}
      end
    end)
    |> case do
      {:ok, valid} -> {:ok, Enum.reverse(valid)}
      error -> error
    end
  end

  @doc """
  Order points oldest first, so geofence and battery transitions are
  evaluated in the order they happened.

  Points without `recorded_at` are stamped with the server time `now`
  (truncated to microseconds, the resolution of `timestamptz`), 1 µs apart in
  the order they were sent. The sort is stable, so points with the same
  timestamp keep their input order (the later ones are then rejected as
  duplicates).
  """
  @spec in_chronological_order([Telemetry.new_point()], Time.t()) :: [Telemetry.new_point()]
  def in_chronological_order(points, now) do
    base = Time.truncate_to_microseconds(now)

    {stamped, _unstamped} =
      Enum.map_reduce(points, 0, fn
        %{recorded_at: nil} = point, unstamped ->
          {%{point | recorded_at: base + unstamped * 1000}, unstamped + 1}

        point, unstamped ->
          {point, unstamped}
      end)

    Enum.sort_by(stamped, & &1.recorded_at)
  end
end
