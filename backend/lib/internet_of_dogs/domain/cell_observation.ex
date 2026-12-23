defmodule InternetOfDogs.Domain.CellObservation do
  @moduledoc """
  The LTE cell a collar was attached to when it uploaded, and the neighbor
  cells its modem reported: the optional `cell` member of both telemetry
  requests (section 3.3 of `protocol/README.md`).

  A cell identity is a coarse location, so observations are private: only the
  device's owner and platform admins read them (`to_json/1`). They are never
  part of an upload response, a live event, a webhook, a push notification or
  anything on the community endpoints.
  """

  alias InternetOfDogs.Domain.{Decode, Time, Uuid, Validation}

  @rats ~w(lte_cat_m nb_iot lte gsm)
  @max_neighbors 6

  # Inclusive bounds, in the order the fields are checked and written.
  @identity_bounds [mcc: {0, 999}, mnc: {0, 999}, tac: {0, 65_535}, cell_id: {0, 268_435_455}]
  @channel_bounds [pci: {0, 503}, earfcn: {0, 262_143}]
  @signal_bounds [rsrp: {-156, -40}, rsrq: {-34, 3}, rssi: {-120, -20}, sinr: {-30, 40}]
  @bounds @identity_bounds ++ @channel_bounds ++ @signal_bounds

  @typedoc "A neighbor cell. The modem reports no global identity for it."
  @type neighbor :: %{
          earfcn: integer(),
          pci: integer(),
          rsrp: integer() | nil,
          rsrq: integer() | nil,
          rssi: integer() | nil,
          sinr: integer() | nil
        }

  @typedoc """
  A decoded `cell`, before validation. Absent and `null` optional fields are
  both `nil`; absent and `null` `neighbors` are both `[]`.
  """
  @type request :: %{
          rat: String.t(),
          mcc: integer(),
          mnc: integer(),
          tac: integer(),
          cell_id: integer(),
          pci: integer() | nil,
          earfcn: integer() | nil,
          rsrp: integer() | nil,
          rsrq: integer() | nil,
          rssi: integer() | nil,
          sinr: integer() | nil,
          neighbors: [neighbor()]
        }

  @typedoc "A validated observation: every field is within `bounds/0`."
  @type new_observation :: request()

  @typedoc "A stored `cell_observations` row."
  @type t :: %{
          id: Uuid.t(),
          device_id: Uuid.t(),
          observed_at: Time.t(),
          received_at: Time.t(),
          rat: String.t(),
          mcc: integer(),
          mnc: integer(),
          tac: integer(),
          cell_id: integer(),
          pci: integer() | nil,
          earfcn: integer() | nil,
          rsrp: integer() | nil,
          rsrq: integer() | nil,
          rssi: integer() | nil,
          sinr: integer() | nil,
          neighbors: [neighbor()]
        }

  @doc "The accepted `rat` values."
  @spec rats() :: [String.t()]
  def rats, do: @rats

  @doc "Most neighbor cells one observation may carry."
  @spec max_neighbors() :: pos_integer()
  def max_neighbors, do: @max_neighbors

  @doc "The inclusive bounds of every integer field."
  @spec bounds() :: [{atom(), {integer(), integer()}}]
  def bounds, do: @bounds

  @doc "Decode the value of a `cell` member (JSON types and required fields)."
  @spec decode(term()) :: Decode.result(request())
  def decode(data) do
    with {:ok, rat} <- Decode.field(data, "rat", &Decode.string/1),
         {:ok, mcc} <- Decode.field(data, "mcc", &Decode.int/1),
         {:ok, mnc} <- Decode.field(data, "mnc", &Decode.int/1),
         {:ok, tac} <- Decode.field(data, "tac", &Decode.int/1),
         {:ok, cell_id} <- Decode.field(data, "cell_id", &Decode.int/1),
         {:ok, pci} <- Decode.nullable_field(data, "pci", &Decode.int/1),
         {:ok, earfcn} <- Decode.nullable_field(data, "earfcn", &Decode.int/1),
         {:ok, signal} <- decode_signal(data),
         {:ok, neighbors} <-
           Decode.nullable_field(data, "neighbors", Decode.list(&decode_neighbor/1)) do
      {:ok,
       Map.merge(signal, %{
         rat: rat,
         mcc: mcc,
         mnc: mnc,
         tac: tac,
         cell_id: cell_id,
         pci: pci,
         earfcn: earfcn,
         neighbors: neighbors || []
       })}
    end
  end

  defp decode_neighbor(data) do
    with {:ok, earfcn} <- Decode.field(data, "earfcn", &Decode.int/1),
         {:ok, pci} <- Decode.field(data, "pci", &Decode.int/1),
         {:ok, signal} <- decode_signal(data) do
      {:ok, Map.merge(signal, %{earfcn: earfcn, pci: pci})}
    end
  end

  defp decode_signal(data) do
    with {:ok, rsrp} <- Decode.nullable_field(data, "rsrp", &Decode.int/1),
         {:ok, rsrq} <- Decode.nullable_field(data, "rsrq", &Decode.int/1),
         {:ok, rssi} <- Decode.nullable_field(data, "rssi", &Decode.int/1),
         {:ok, sinr} <- Decode.nullable_field(data, "sinr", &Decode.int/1) do
      {:ok, %{rsrp: rsrp, rsrq: rsrq, rssi: rssi, sinr: sinr}}
    end
  end

  @doc """
  Validate a decoded observation. Only the first problem is reported; one in
  a neighbor names its zero-based index (`neighbors[1]: pci must be ...`).
  """
  @spec validate(request()) :: {:ok, new_observation()} | {:error, String.t()}
  def validate(request) do
    with :ok <- check_rat(request.rat),
         :ok <- check_bounds(request, @bounds),
         :ok <- check_neighbors(request.neighbors) do
      {:ok, request}
    end
  end

  @doc """
  Validate the optional `cell` of a telemetry request (`nil` when it had
  none), naming it in the error.
  """
  @spec validate_optional(request() | nil) ::
          {:ok, new_observation() | nil} | {:error, String.t()}
  def validate_optional(nil), do: {:ok, nil}

  def validate_optional(request) do
    with {:error, message} <- validate(request), do: {:error, "cell: " <> message}
  end

  defp check_rat(rat) when rat in @rats, do: :ok
  defp check_rat(_rat), do: {:error, "rat must be one of: " <> Enum.join(@rats, ", ")}

  # Required fields are never `nil` here: `decode/1` rejects them.
  defp check_bounds(data, bounds) do
    Enum.reduce_while(bounds, :ok, fn {field, {min, max}}, :ok ->
      name = Atom.to_string(field)

      case Validation.optional_int_in_range(Map.fetch!(data, field), name, min, max) do
        {:ok, _} -> {:cont, :ok}
        {:error, _} = error -> {:halt, error}
      end
    end)
  end

  defp check_neighbors(neighbors) when length(neighbors) > @max_neighbors,
    do: {:error, "neighbors must contain at most #{@max_neighbors} items"}

  defp check_neighbors(neighbors) do
    neighbors
    |> Enum.with_index()
    |> Enum.reduce_while(:ok, fn {neighbor, index}, :ok ->
      case check_bounds(neighbor, @channel_bounds ++ @signal_bounds) do
        :ok -> {:cont, :ok}
        {:error, message} -> {:halt, {:error, "neighbors[#{index}]: " <> message}}
      end
    end)
  end

  @doc "A stored observation, for the owner and admin reads only."
  @spec to_json(t()) :: Jason.OrderedObject.t()
  def to_json(observation) do
    Jason.OrderedObject.new([
      {"id", observation.id},
      {"device_id", observation.device_id},
      {"observed_at", Time.to_rfc3339(observation.observed_at)},
      {"received_at", Time.to_rfc3339(observation.received_at)},
      {"rat", observation.rat},
      {"mcc", observation.mcc},
      {"mnc", observation.mnc},
      {"tac", observation.tac},
      {"cell_id", observation.cell_id},
      {"pci", observation.pci},
      {"earfcn", observation.earfcn},
      {"rsrp", observation.rsrp},
      {"rsrq", observation.rsrq},
      {"rssi", observation.rssi},
      {"sinr", observation.sinr},
      {"neighbors", Enum.map(observation.neighbors, &neighbor_to_json/1)}
    ])
  end

  @doc """
  The body of both read endpoints: `device_id`, `count` and the
  `observations`, newest first.
  """
  @spec list_to_json(Uuid.t(), [t()]) :: Jason.OrderedObject.t()
  def list_to_json(device_id, observations) do
    Jason.OrderedObject.new([
      {"device_id", device_id},
      {"count", length(observations)},
      {"observations", Enum.map(observations, &to_json/1)}
    ])
  end

  @doc "A neighbor cell of an observation, with `null` for what was not reported."
  @spec neighbor_to_json(neighbor()) :: Jason.OrderedObject.t()
  def neighbor_to_json(neighbor) do
    Jason.OrderedObject.new([
      {"earfcn", neighbor.earfcn},
      {"pci", neighbor.pci},
      {"rsrp", neighbor.rsrp},
      {"rsrq", neighbor.rsrq},
      {"rssi", neighbor.rssi},
      {"sinr", neighbor.sinr}
    ])
  end
end
