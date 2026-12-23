defmodule InternetOfDogs.DB.CellObservations do
  @moduledoc """
  The private `cell_observations` rows: the ingestion write, and the owner
  and admin reads.

  Besides this module, only the admin cell listing reads this table
  (`InternetOfDogs.DB.Admin.list_cells/1` and `get_cell_detail/2`). Nothing
  else may: a cell identity is a coarse location
  (`InternetOfDogs.Domain.CellObservation`).
  """

  alias InternetOfDogs.DB
  alias InternetOfDogs.Domain.{CellObservation, QueryParams, Time}

  @columns "id::text, device_id::text, observed_at, received_at, rat, mcc, mnc, tac, cell_id, " <>
             "pci, earfcn, rsrp, rsrq, rssi, sinr, neighbors"

  @doc """
  Store a validated observation of a device. `observed_at` is the
  `recorded_at` of the newest point stored by the same upload.
  """
  @spec insert(String.t(), Time.t(), CellObservation.new_observation()) ::
          {:ok, CellObservation.t()} | {:error, DB.error()}
  def insert(device_id, observed_at, observation) do
    sql =
      """
      INSERT INTO cell_observations (
               device_id, observed_at, rat, mcc, mnc, tac, cell_id,
               pci, earfcn, rsrp, rsrq, rssi, sinr, neighbors
             )
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)
             RETURNING \
      """ <> @columns

    params = [
      DB.uuid_param(device_id),
      DB.timestamp_param(observed_at),
      observation.rat,
      observation.mcc,
      observation.mnc,
      observation.tac,
      observation.cell_id,
      observation.pci,
      observation.earfcn,
      observation.rsrp,
      observation.rsrq,
      observation.rssi,
      observation.sinr,
      Enum.map(observation.neighbors, &encode_neighbor/1)
    ]

    with {:ok, row} <- DB.one(DB.query(sql, params), :not_found), do: {:ok, decode(row)}
  end

  @doc """
  Observations of a device, newest first, filtered by an inclusive
  `[from, to]` range of `observed_at`. Missing bounds are open-ended.
  """
  @spec list(String.t(), QueryParams.history_query()) ::
          {:ok, [CellObservation.t()]} | {:error, DB.error()}
  def list(device_id, query) do
    sql = """
    SELECT #{@columns}
         FROM cell_observations
         WHERE device_id = $1
           AND observed_at >= COALESCE($2::timestamptz, '-infinity'::timestamptz)
           AND observed_at <= COALESCE($3::timestamptz, 'infinity'::timestamptz)
         ORDER BY observed_at DESC, cell_observations.id DESC
         LIMIT $4\
    """

    params = [
      DB.uuid_param(device_id),
      DB.timestamp_param(query.from),
      DB.timestamp_param(query.to),
      query.limit
    ]

    DB.all(DB.query(sql, params), &decode/1)
  end

  # Only the fields the collar reported: an absent one is not stored as null.
  defp encode_neighbor(neighbor), do: Map.reject(neighbor, fn {_field, value} -> value == nil end)

  @doc "A neighbor cell as stored in `neighbors`; fields not stored are `nil`."
  @spec decode_neighbor(map()) :: CellObservation.neighbor()
  def decode_neighbor(stored) do
    %{
      earfcn: Map.fetch!(stored, "earfcn"),
      pci: Map.fetch!(stored, "pci"),
      rsrp: stored["rsrp"],
      rsrq: stored["rsrq"],
      rssi: stored["rssi"],
      sinr: stored["sinr"]
    }
  end

  defp decode([
         id,
         device_id,
         observed_at,
         received_at,
         rat,
         mcc,
         mnc,
         tac,
         cell_id,
         pci,
         earfcn,
         rsrp,
         rsrq,
         rssi,
         sinr,
         neighbors
       ]) do
    %{
      id: id,
      device_id: device_id,
      observed_at: DB.timestamp(observed_at),
      received_at: DB.timestamp(received_at),
      rat: rat,
      mcc: mcc,
      mnc: mnc,
      tac: tac,
      cell_id: cell_id,
      pci: pci,
      earfcn: earfcn,
      rsrp: rsrp,
      rsrq: rsrq,
      rssi: rssi,
      sinr: sinr,
      neighbors: Enum.map(neighbors, &decode_neighbor/1)
    }
  end
end
