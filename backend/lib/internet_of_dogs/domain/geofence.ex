defmodule InternetOfDogs.Domain.Geofence do
  @moduledoc """
  Pure geofence state machine. The database tells whether a telemetry point
  is inside a safe zone; this module decides how that observation changes the
  stored per-zone state and whether it raises an alert. Late, out-of-order
  points never move the state backwards.
  """

  alias InternetOfDogs.Domain.{Alert, Time, Validation}

  @typedoc "The last known position of a device relative to one safe zone."
  @type zone_state :: %{is_inside: boolean(), updated_at: Time.t()}

  @typedoc """
  `:record_initial` (first observation: store it, no alert), `{:advance,
  alert}` (at least as recent as the stored state: overwrite it and raise
  `alert` if the device crossed the boundary) or `:ignore_stale` (older than
  the stored state: keep it, no alert).
  """
  @type decision :: :record_initial | {:advance, Alert.alert_type() | nil} | :ignore_stale

  @typedoc "Inside/outside status of a single telemetry point for one safe zone."
  @type zone_status :: %{
          safe_zone_id: String.t(),
          name: String.t(),
          inside: boolean(),
          distance_m: float()
        }

  @spec decide(zone_state() | nil, boolean(), Time.t()) :: decision()
  def decide(nil, _is_inside, _recorded_at), do: :record_initial

  def decide(%{updated_at: updated_at}, _is_inside, recorded_at) when recorded_at < updated_at,
    do: :ignore_stale

  def decide(%{is_inside: was_inside}, is_inside, _recorded_at),
    do: {:advance, transition(was_inside, is_inside)}

  defp transition(true, false), do: :exited_safe_zone
  defp transition(false, true), do: :entered_safe_zone
  defp transition(_was_inside, _is_inside), do: nil

  @spec status_to_json(zone_status()) :: Jason.OrderedObject.t()
  def status_to_json(status) do
    Jason.OrderedObject.new([
      {"safe_zone_id", status.safe_zone_id},
      {"name", status.name},
      {"inside", status.inside},
      {"distance_m", Validation.to_precision(status.distance_m, 2)}
    ])
  end
end
