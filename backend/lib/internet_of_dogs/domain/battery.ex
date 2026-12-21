defmodule InternetOfDogs.Domain.Battery do
  @moduledoc """
  Battery power-saving tiers and the low/critical battery alerts derived from
  them (section 7 of `protocol/README.md`).

  The tier rule mirrors `classify_battery_tier_with_hysteresis` in
  `firmware/crates/tracker-core/src/battery.rs`. The hysteresis band keeps a
  battery sitting near a threshold from flipping tiers (and raising an alert)
  on every report. The telemetry payload carries no charging flag, so the
  firmware's "charging is always normal" rule is not applied here.
  """

  alias InternetOfDogs.Domain.{Alert, Time}

  @low_battery_pct 20
  @critical_battery_pct 10
  @low_exit_pct 25
  @critical_exit_pct 15

  @type tier :: :normal | :low | :critical

  @typedoc """
  What to do with the stored tier after a new telemetry point: `:keep` it (no
  battery reading, or a late out-of-order point), or store `tier` as of the
  point's `recorded_at`, raising `alert` (only when the battery got worse).
  """
  @type decision :: :keep | {:advance, tier(), Alert.alert_type() | nil}

  @doc "At or below this state of charge the battery is low."
  def low_battery_pct, do: @low_battery_pct

  @doc "At or below this state of charge the battery is critical."
  def critical_battery_pct, do: @critical_battery_pct

  @doc "A low or critical battery returns to normal only at or above this charge."
  def low_exit_pct, do: @low_exit_pct

  @doc "A critical battery returns to low only at or above this charge."
  def critical_exit_pct, do: @critical_exit_pct

  @doc """
  The tier for `battery_pct` given the previous tier. Getting worse is
  immediate; getting better requires crossing an exit threshold.
  """
  @spec next_tier(tier(), integer()) :: tier()
  def next_tier(:normal, pct) when pct <= @critical_battery_pct, do: :critical
  def next_tier(:normal, pct) when pct <= @low_battery_pct, do: :low
  def next_tier(:normal, _pct), do: :normal
  def next_tier(:low, pct) when pct <= @critical_battery_pct, do: :critical
  def next_tier(:low, pct) when pct >= @low_exit_pct, do: :normal
  def next_tier(:low, _pct), do: :low
  def next_tier(:critical, pct) when pct >= @low_exit_pct, do: :normal
  def next_tier(:critical, pct) when pct >= @critical_exit_pct, do: :low
  def next_tier(:critical, _pct), do: :critical

  @doc """
  Decide how a telemetry point changes the stored battery tier.

  `prior_updated_at` is the `recorded_at` of the point that last set the tier
  (`nil` if none has). A point recorded at the same instant still counts.
  """
  @spec decide(tier(), Time.t() | nil, integer() | nil, Time.t()) :: decision()
  def decide(_prior_tier, _prior_updated_at, nil, _recorded_at), do: :keep

  def decide(_prior_tier, prior_updated_at, _pct, recorded_at)
      when is_integer(prior_updated_at) and recorded_at < prior_updated_at,
      do: :keep

  def decide(prior_tier, _prior_updated_at, pct, _recorded_at) do
    tier = next_tier(prior_tier, pct)
    {:advance, tier, alert_for(prior_tier, tier)}
  end

  defp alert_for(:normal, :low), do: :low_battery
  defp alert_for(:normal, :critical), do: :critical_battery
  defp alert_for(:low, :critical), do: :critical_battery
  defp alert_for(_previous, _next), do: nil

  @doc "The message stored with a battery alert, e.g. `Luna battery is low (19%)`."
  @spec alert_message(tier(), String.t(), integer()) :: String.t()
  def alert_message(tier, device_name, battery_pct),
    do: "#{device_name} battery is #{tier_to_string(tier)} (#{battery_pct}%)"

  @doc "The value stored in `devices.battery_tier` and sent over the API."
  @spec tier_to_string(tier()) :: String.t()
  def tier_to_string(:normal), do: "normal"
  def tier_to_string(:low), do: "low"
  def tier_to_string(:critical), do: "critical"

  @spec tier_from_string(String.t()) :: {:ok, tier()} | :error
  def tier_from_string("normal"), do: {:ok, :normal}
  def tier_from_string("low"), do: {:ok, :low}
  def tier_from_string("critical"), do: {:ok, :critical}
  def tier_from_string(_), do: :error
end
