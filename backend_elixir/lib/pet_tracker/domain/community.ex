defmodule PetTracker.Domain.Community do
  @moduledoc """
  The materialized community-map projection of a device
  (`devices.community_*`), recomputed by telemetry ingestion. A port of the
  projection half of `pet_tracker/domain/community.gleam`; the read path
  (`GET /api/v1/community/pets`) arrives in a later PR.

  | `map_visibility` | Visible to other owners |
  | --- | --- |
  | `community` | always, once the device has a fix |
  | `lost_only` (the default) | only while the pet is reported lost |
  | `private` | never |

  Unless the pet is lost or its owner turned `approximate_location` off, the
  published position is a static, owner-keyed anchor inside the fix's 150 m
  grid cell: the cell centre plus an offset of at most 40 m derived from
  `HMAC-SHA256(k_loc, "cell:<owner id>:<row>:<column>")`, with
  `k_loc = HMAC-SHA256(SECRET_KEY_BASE, "community-location-v1")`.
  """

  alias PetTracker.Domain.{Sharing, Time, Validation}

  @approximate_radius_m 150
  @metres_per_degree 111_320.0
  @cell_size_m 150.0
  @jitter_radius_m 40.0
  # Longitude cells stop shrinking near the poles.
  @min_cos_latitude 0.1
  @location_key_label "community-location-v1"

  @type last_location :: %{latitude: float(), longitude: float(), recorded_at: Time.t()}

  @type projection :: %{
          latitude: float(),
          longitude: float(),
          recorded_at: Time.t(),
          is_lost: boolean(),
          is_approximate: boolean(),
          approximate_radius_m: integer() | nil
        }

  @doc "The advertised accuracy of an approximate position, in metres."
  def approximate_radius_m, do: @approximate_radius_m

  @spec visible_on_community_map?(Sharing.visibility(), boolean()) :: boolean()
  def visible_on_community_map?(:community, _is_lost), do: true
  def visible_on_community_map?(:lost_only, is_lost), do: is_lost
  def visible_on_community_map?(:private, _is_lost), do: false

  @doc "Whether a lost report is in force at `now`: reported and not expired."
  @spec effectively_lost?(boolean(), Time.t() | nil, Time.t()) :: boolean()
  def effectively_lost?(true, expires_at, now) when is_integer(expires_at), do: expires_at > now
  def effectively_lost?(_is_lost, _expires_at, _now), do: false

  @doc """
  What other owners should see of a device right now, or `nil` when it is
  hidden or has no fix yet.
  """
  @spec project_for_storage(keyword()) :: projection() | nil
  def project_for_storage(opts) do
    effective_lost =
      effectively_lost?(
        Keyword.fetch!(opts, :is_lost),
        Keyword.fetch!(opts, :lost_expires_at),
        Keyword.fetch!(opts, :now)
      )

    location = Keyword.fetch!(opts, :last_location)
    visible = visible_on_community_map?(Keyword.fetch!(opts, :map_visibility), effective_lost)

    cond do
      location == nil or not visible ->
        nil

      effective_lost or not Keyword.fetch!(opts, :approximate_location) ->
        %{
          latitude: location.latitude,
          longitude: location.longitude,
          recorded_at: location.recorded_at,
          is_lost: effective_lost,
          is_approximate: false,
          approximate_radius_m: nil
        }

      true ->
        {latitude, longitude} =
          fuzz(
            Keyword.fetch!(opts, :secret_key_base),
            Keyword.fetch!(opts, :owner_id),
            location.latitude,
            location.longitude
          )

        %{
          latitude: latitude,
          longitude: longitude,
          recorded_at: location.recorded_at,
          is_lost: false,
          is_approximate: true,
          approximate_radius_m: @approximate_radius_m
        }
    end
  end

  @doc """
  Whether going from the stored projection `before` to `after` changes what
  other owners see. A lost pet publishes every advancing fix; otherwise only
  the position, the lost flag and the accuracy count.
  """
  @spec has_published_change?(projection() | nil, projection() | nil) :: boolean()
  def has_published_change?(nil, nil), do: false
  def has_published_change?(_before, %{is_lost: true}), do: true

  def has_published_change?(%{} = before, %{} = later),
    do: published_view(before) != published_view(later)

  def has_published_change?(_before, _after), do: true

  defp published_view(projection) do
    {projection.latitude, projection.longitude, projection.is_lost, projection.is_approximate,
     projection.approximate_radius_m}
  end

  @doc """
  Whether the stored projection must be replaced by `after`: it publishes a
  change and is not identical to what is stored already.
  """
  @spec needs_update?(projection() | nil, projection() | nil) :: boolean()
  def needs_update?(before, later), do: before != later and has_published_change?(before, later)

  # Location fuzzing -------------------------------------------------------

  @doc "The `{row, column}` of the 150 m grid cell containing a fix."
  @spec cell(float(), float()) :: {integer(), integer()}
  def cell(latitude, longitude) do
    grid = grid_cell(latitude, longitude)
    {trunc(grid.y), trunc(grid.x)}
  end

  defp grid_cell(latitude, longitude) do
    cell_lat = @cell_size_m / @metres_per_degree
    y = Float.floor(latitude / cell_lat)
    center_lat = (y + 0.5) * cell_lat
    lng_scale = @metres_per_degree * longitude_factor(center_lat)
    cell_lng = @cell_size_m / lng_scale
    x = Float.floor(longitude / cell_lng)
    center_lng = (x + 0.5) * cell_lng
    %{y: y, x: x, center_lat: center_lat, center_lng: center_lng, lng_scale: lng_scale}
  end

  @doc """
  The anchor published for an approximate fix: the centre of its 150 m cell
  plus a uniform offset of at most 40 m that depends only on the owner and
  the cell.
  """
  @spec fuzz(String.t(), String.t(), float(), float()) :: {float(), float()}
  def fuzz(secret_key_base, owner_id, latitude, longitude) do
    grid = grid_cell(latitude, longitude)
    message = "cell:#{owner_id}:#{trunc(grid.y)}:#{trunc(grid.x)}"

    <<a::unsigned-big-32, b::unsigned-big-32, _::binary>> =
      :crypto.mac(:hmac, :sha256, location_key(secret_key_base), message)

    u = a / 4_294_967_296.0
    v = b / 4_294_967_296.0
    # Uniform on a disc: r = R * sqrt(u), theta = 2 * pi * v. Gleam's
    # `float.square_root` is `math:pow(u, 0.5)`, which differs from
    # `math:sqrt/1` in the last bit for about 0.1% of inputs.
    r = @jitter_radius_m * :math.pow(u, 0.5)
    theta = 2.0 * :math.pi() * v
    fuzzed_lat = grid.center_lat + r * :math.sin(theta) / @metres_per_degree
    fuzzed_lng = grid.center_lng + r * :math.cos(theta) / grid.lng_scale

    {Validation.to_precision(clamp(fuzzed_lat, -90.0, 90.0), 6),
     Validation.to_precision(wrap_longitude(fuzzed_lng), 6)}
  end

  defp location_key(secret_key_base),
    do: :crypto.mac(:hmac, :sha256, secret_key_base, @location_key_label)

  defp longitude_factor(latitude),
    do: max(:math.cos(latitude * :math.pi() / 180.0), @min_cos_latitude)

  defp clamp(value, lower, upper), do: value |> max(lower) |> min(upper)

  defp wrap_longitude(longitude) when longitude > 180.0, do: longitude - 360.0
  defp wrap_longitude(longitude) when longitude < -180.0, do: longitude + 360.0
  defp wrap_longitude(longitude), do: longitude
end
