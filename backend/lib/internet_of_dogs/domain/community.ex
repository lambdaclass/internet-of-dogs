defmodule InternetOfDogs.Domain.Community do
  @moduledoc """
  The community pet map: what other owners may see of a device. Ported from
  the original Gleam backend.

  What other owners see is a *materialized projection*: telemetry ingestion
  and the sharing and lost endpoints compute it with `project_for_storage/1`
  and store it in `devices.community_*`. The community read path
  (`GET /api/v1/community/pets`) selects and filters only those columns and
  decodes them straight into a `t:pet/0`, so its spatial filters and `LIMIT`
  can only ever reveal what the map itself shows, and private device data
  (hardware id, battery, configuration, safe zones, history, the real
  location) cannot leak through it by construction.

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

  alias InternetOfDogs.Domain.{Sharing, Time, Uuid, Validation}

  @approximate_radius_m 150
  @metres_per_degree 111_320.0
  @cell_size_m 150.0
  @jitter_radius_m 40.0
  # Longitude cells stop shrinking near the poles.
  @min_cos_latitude 0.1
  # Mean Earth radius, the same sphere PostGIS uses for
  # `ST_DWithin(..., use_spheroid => false)`.
  @earth_radius_m 6_371_008.8
  @location_key_label "community-location-v1"

  @typedoc """
  What another owner sees of a pet (Gleam `CommunityPet`).

  - `owner_handle`: the owner's optional public handle; `nil` shows only the
    pet name.
  - `status`: `"lost"` while the pet is reported lost, else `"community"`
    (`status/1`).
  - `approximate_radius_m`: `150` for approximate positions, `nil` for exact
    ones.
  """
  @type pet :: %{
          pet_id: Uuid.t(),
          name: String.t(),
          owner_handle: String.t() | nil,
          status: String.t(),
          is_lost: boolean(),
          latitude: float(),
          longitude: float(),
          is_approximate: boolean(),
          approximate_radius_m: integer() | nil,
          recorded_at: Time.t()
        }

  @typedoc """
  How a write changed what other owners see of a pet (Gleam
  `CommunityDiff`): it appeared on or changed on the community map
  (`{:published, pet}`), it left the map (`:removed`), or nothing other
  owners see changed and nothing is published (`:unchanged`).
  """
  @type diff :: {:published, pet()} | :removed | :unchanged

  @typedoc "The newest stored fix of a device (`devices.last_*`); it never reaches another owner."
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

  defp radians(degrees), do: degrees * :math.pi() / 180.0

  @doc """
  Great-circle distance in metres between two `{latitude, longitude}` points,
  on the same sphere as `ST_DWithin(..., use_spheroid => false)`.
  """
  @spec distance_m({float(), float()}, {float(), float()}) :: float()
  def distance_m({from_lat, from_lng}, {to_lat, to_lng}) do
    lat1 = radians(from_lat)
    lat2 = radians(to_lat)
    dlat = lat2 - lat1
    dlng = radians(to_lng - from_lng)
    s1 = :math.sin(dlat / 2.0)
    s2 = :math.sin(dlng / 2.0)
    h = s1 * s1 + :math.cos(lat1) * :math.cos(lat2) * s2 * s2
    # `float.min(h, 1.0)`.
    capped = if h < 1.0, do: h, else: 1.0
    2.0 * @earth_radius_m * :math.asin(square_root_or_zero(capped))
  end

  # `result.unwrap(float.square_root(x), 0.0)`: gleam_stdlib computes
  # `math:pow(x, 0.5)` (not `math:sqrt/1`, which differs in the last bit) and
  # fails for negative input.
  defp square_root_or_zero(x) when x < 0.0, do: 0.0
  defp square_root_or_zero(x), do: :math.pow(x, 0.5)

  # JSON -------------------------------------------------------------------

  @doc "`\"lost\"` or `\"community\"`, as `t:pet/0`'s `status` reports it."
  @spec status(boolean()) :: String.t()
  def status(true), do: "lost"
  def status(false), do: "community"

  @doc "A community pet as JSON, in the Gleam key order."
  @spec to_json(pet()) :: Jason.OrderedObject.t()
  def to_json(pet) do
    Jason.OrderedObject.new([
      {"pet_id", pet.pet_id},
      {"name", pet.name},
      {"owner_handle", pet.owner_handle},
      {"status", pet.status},
      {"is_lost", pet.is_lost},
      {"latitude", pet.latitude},
      {"longitude", pet.longitude},
      {"is_approximate", pet.is_approximate},
      {"approximate_radius_m", pet.approximate_radius_m},
      {"recorded_at", Time.to_rfc3339(pet.recorded_at)}
    ])
  end
end
