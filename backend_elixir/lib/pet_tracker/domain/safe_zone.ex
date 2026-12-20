defmodule PetTracker.Domain.SafeZone do
  @moduledoc """
  Geofences ("safe zones") attached to a device: circles (a center and a
  radius) and polygons (a closed ring of vertices, see
  `PetTracker.Domain.Polygon`). The shape of a zone is fixed when it is
  created. A port of the Gleam backend's `pet_tracker/domain/safe_zone.gleam`.

  `Option` fields are `nil` when absent. Geometries are compared with
  `===`/`!==` (Gleam's `==`), so `0.0` and `-0.0` differ.
  """

  alias PetTracker.Domain.{Decode, Polygon, Time, Validation}

  @max_radius_m 100_000.0

  @editable_fields ["name", "center_lat", "center_lng", "radius_m", "vertices", "active"]
  @read_only_fields ["id", "device_id", "shape", "created_at"]

  @vertices_need_polygon ~s(vertices requires shape "polygon")

  @type shape :: :circle | :polygon

  @typedoc """
  The geometry of a safe zone: `{:circle, center_lat, center_lng, radius_m}`
  or `{:polygon, vertices}`, a closed ring (the last vertex repeats the first
  one).
  """
  @type geometry :: {:circle, float(), float(), float()} | {:polygon, [Polygon.vertex()]}

  @type t :: %{
          id: String.t(),
          device_id: String.t(),
          name: String.t(),
          geometry: geometry(),
          active: boolean(),
          created_at: Time.t()
        }

  @typedoc """
  The raw body of a `POST /api/v1/devices/:id/safe-zones` request. `shape`
  defaults to `"circle"`, which needs the three circle fields; `"polygon"`
  needs `vertices`. Every field of the other shape is rejected.
  """
  @type request :: %{
          name: String.t(),
          shape: String.t() | nil,
          center_lat: float() | nil,
          center_lng: float() | nil,
          radius_m: float() | nil,
          vertices: [Polygon.vertex()] | nil
        }

  @typedoc "A validated safe zone definition."
  @type new_safe_zone :: %{name: String.t(), geometry: geometry()}

  @typedoc """
  The raw body of a safe zone `PATCH` request. `fields` lists every key of
  the JSON object, so unknown keys can be rejected.
  """
  @type patch_request :: %{
          fields: [String.t()],
          name: String.t() | nil,
          shape: String.t() | nil,
          center_lat: float() | nil,
          center_lng: float() | nil,
          radius_m: float() | nil,
          vertices: [Polygon.vertex()] | nil,
          active: boolean() | nil
        }

  @typedoc """
  A validated partial update: `nil` keeps the current value. `shape` is only
  the shape the client expects the zone to have.
  """
  @type patch :: %{
          name: String.t() | nil,
          shape: shape() | nil,
          center_lat: float() | nil,
          center_lng: float() | nil,
          radius_m: float() | nil,
          vertices: [Polygon.vertex()] | nil,
          active: boolean() | nil
        }

  @doc """
  Upper bound for a safe zone radius. Larger circles are almost certainly a
  client bug (e.g. kilometres sent as metres) rather than a real pet yard.
  """
  @spec max_radius_m() :: float()
  def max_radius_m, do: @max_radius_m

  @doc "The value stored in the `safe_zones.shape` column and sent as `shape`."
  @spec shape_to_string(shape()) :: String.t()
  def shape_to_string(:circle), do: "circle"
  def shape_to_string(:polygon), do: "polygon"

  @spec shape_from_string(String.t()) :: {:ok, shape()} | :error
  def shape_from_string("circle"), do: {:ok, :circle}
  def shape_from_string("polygon"), do: {:ok, :polygon}
  def shape_from_string(_value), do: :error

  @spec shape(geometry()) :: shape()
  def shape({:circle, _center_lat, _center_lng, _radius_m}), do: :circle
  def shape({:polygon, _vertices}), do: :polygon

  @doc "Decode a creation request body (`request_decoder` in Gleam)."
  @spec decode_request(term()) :: Decode.result(request())
  def decode_request(json) do
    with {:ok, name} <- Decode.field(json, "name", &Decode.string/1),
         {:ok, shape} <- Decode.present_field(json, "shape", &Decode.string/1),
         {:ok, center_lat} <- Decode.present_field(json, "center_lat", &Decode.number/1),
         {:ok, center_lng} <- Decode.present_field(json, "center_lng", &Decode.number/1),
         {:ok, radius_m} <- Decode.present_field(json, "radius_m", &Decode.number/1),
         {:ok, vertices} <-
           Decode.present_field(json, "vertices", Decode.list(&Polygon.decode_vertex/1)) do
      {:ok,
       %{
         name: name,
         shape: shape,
         center_lat: center_lat,
         center_lng: center_lng,
         radius_m: radius_m,
         vertices: vertices
       }}
    end
  end

  @spec validate(request()) :: {:ok, new_safe_zone()} | {:error, String.t()}
  def validate(request) do
    with {:ok, name} <- Validation.non_empty(request.name, "name"),
         {:ok, shape} <- request_shape(request.shape),
         {:ok, geometry} <- validate_geometry(shape, request) do
      {:ok, %{name: name, geometry: geometry}}
    end
  end

  defp request_shape(nil), do: {:ok, :circle}
  defp request_shape(shape), do: parse_shape(shape)

  defp validate_geometry(:circle, request), do: validate_circle(request)
  defp validate_geometry(:polygon, request), do: validate_polygon(request)

  defp validate_circle(request) do
    with :ok <- reject_vertices(request.vertices),
         {:ok, center_lat} <- required(request.center_lat, "center_lat"),
         {:ok, center_lng} <- required(request.center_lng, "center_lng"),
         {:ok, radius_m} <- required(request.radius_m, "radius_m"),
         {:ok, center_lat} <- Validation.latitude(center_lat, "center_lat"),
         {:ok, center_lng} <- Validation.longitude(center_lng, "center_lng"),
         {:ok, radius_m} <- validate_radius(radius_m) do
      {:ok, {:circle, center_lat, center_lng, radius_m}}
    end
  end

  defp reject_vertices(nil), do: :ok
  defp reject_vertices(_vertices), do: {:error, @vertices_need_polygon}

  defp validate_polygon(request) do
    with :ok <- reject_circle_fields(request.center_lat, request.center_lng, request.radius_m),
         {:ok, vertices} <- required(request.vertices, "vertices"),
         {:ok, polygon} <- Polygon.validate(vertices) do
      {:ok, {:polygon, Polygon.vertices(polygon)}}
    end
  end

  defp reject_circle_fields(center_lat, center_lng, radius_m) do
    present =
      Enum.find(
        [{"center_lat", center_lat}, {"center_lng", center_lng}, {"radius_m", radius_m}],
        fn {_field, value} -> value != nil end
      )

    case present do
      {field, _value} ->
        {:error, field <> ~s[ is not allowed with shape "polygon" (use vertices)]}

      nil ->
        :ok
    end
  end

  defp parse_shape(value) do
    case shape_from_string(value) do
      {:ok, shape} -> {:ok, shape}
      :error -> {:error, ~s(shape must be "circle" or "polygon")}
    end
  end

  # The same message the request decoder gives for a missing field.
  defp required(nil, field), do: {:error, "Missing required field: " <> field}
  defp required(value, _field), do: {:ok, value}

  # Partial updates --------------------------------------------------------

  @doc """
  The fields `PATCH /api/v1/devices/:id/safe-zones/:zone_id` may change:
  `name` and `active` for every zone, the circle fields for circles, and
  `vertices` for polygons.
  """
  @spec editable_fields() :: [String.t()]
  def editable_fields, do: @editable_fields

  @doc """
  Fields of the safe zone JSON that a patch may echo back but never changes.
  A `shape` other than the zone's own is rejected.
  """
  @spec read_only_fields() :: [String.t()]
  def read_only_fields, do: @read_only_fields

  @doc "Decode a `PATCH` body (`patch_decoder` in Gleam)."
  @spec decode_patch(term()) :: Decode.result(patch_request())
  def decode_patch(json) do
    with {:ok, fields} <- Decode.object_keys(json),
         {:ok, name} <- Decode.present_field(json, "name", &Decode.string/1),
         {:ok, shape} <- Decode.present_field(json, "shape", &Decode.string/1),
         {:ok, center_lat} <- Decode.present_field(json, "center_lat", &Decode.number/1),
         {:ok, center_lng} <- Decode.present_field(json, "center_lng", &Decode.number/1),
         {:ok, radius_m} <- Decode.present_field(json, "radius_m", &Decode.number/1),
         {:ok, vertices} <-
           Decode.present_field(json, "vertices", Decode.list(&Polygon.decode_vertex/1)),
         {:ok, active} <- Decode.present_field(json, "active", &Decode.bool/1) do
      {:ok,
       %{
         fields: fields,
         name: name,
         shape: shape,
         center_lat: center_lat,
         center_lng: center_lng,
         radius_m: radius_m,
         vertices: vertices,
         active: active
       }}
    end
  end

  @doc """
  Reject unknown keys and empty patches, validate every present field with
  the same rules as zone creation, and reject patches that mix the fields of
  both shapes. Whether the fields match the stored zone's shape is checked by
  `apply_patch/2`.
  """
  @spec validate_patch(patch_request()) :: {:ok, patch()} | {:error, String.t()}
  def validate_patch(request) do
    with :ok <-
           Validation.check_patch_fields(request.fields, @editable_fields, @read_only_fields),
         {:ok, shape} <- optional(request.shape, &parse_shape/1),
         :ok <- check_patch_shape(shape, request),
         {:ok, name} <- optional(request.name, &Validation.non_empty(&1, "name")),
         {:ok, center_lat} <-
           optional(request.center_lat, &Validation.latitude(&1, "center_lat")),
         {:ok, center_lng} <-
           optional(request.center_lng, &Validation.longitude(&1, "center_lng")),
         {:ok, radius_m} <- optional(request.radius_m, &validate_radius/1),
         {:ok, vertices} <- optional(request.vertices, &validate_vertices/1) do
      {:ok,
       %{
         name: name,
         shape: shape,
         center_lat: center_lat,
         center_lng: center_lng,
         radius_m: radius_m,
         vertices: vertices,
         active: request.active
       }}
    end
  end

  defp check_patch_shape(shape, request) do
    circle_fields =
      request.center_lat != nil or request.center_lng != nil or request.radius_m != nil

    case {shape, request.vertices} do
      {:polygon, _} ->
        reject_circle_fields(request.center_lat, request.center_lng, request.radius_m)

      {:circle, vertices} when vertices != nil ->
        {:error, @vertices_need_polygon}

      {nil, vertices} when vertices != nil and circle_fields ->
        {:error, "vertices cannot be combined with center_lat, center_lng or radius_m"}

      {_, _} ->
        :ok
    end
  end

  defp validate_vertices(vertices) do
    with {:ok, polygon} <- Polygon.validate(vertices), do: {:ok, Polygon.vertices(polygon)}
  end

  defp optional(nil, _validate), do: {:ok, nil}
  defp optional(value, validate), do: validate.(value)

  @doc """
  Merge a validated patch onto a stored zone. Fails when the patch changes
  the shape or sets fields of the other shape.
  """
  @spec apply_patch(t(), patch()) :: {:ok, t()} | {:error, String.t()}
  def apply_patch(zone, patch) do
    current = shape(zone.geometry)

    with :ok <- check_same_shape(patch.shape, current),
         {:ok, geometry} <- patch_geometry(zone.geometry, patch) do
      {:ok,
       %{
         zone
         | name: unwrap(patch.name, zone.name),
           geometry: geometry,
           active: unwrap(patch.active, zone.active)
       }}
    end
  end

  defp check_same_shape(requested, current) when requested != nil and requested !== current,
    do: {:error, "shape cannot be changed: this safe zone is a " <> shape_to_string(current)}

  defp check_same_shape(_requested, _current), do: :ok

  defp patch_geometry({:circle, _, _, _}, %{vertices: vertices}) when vertices != nil,
    do: {:error, "vertices can only be changed on a polygon safe zone"}

  defp patch_geometry({:circle, center_lat, center_lng, radius_m}, patch) do
    {:ok,
     {:circle, unwrap(patch.center_lat, center_lat), unwrap(patch.center_lng, center_lng),
      unwrap(patch.radius_m, radius_m)}}
  end

  defp patch_geometry(
         {:polygon, vertices},
         %{center_lat: nil, center_lng: nil, radius_m: nil} = patch
       ),
       do: {:ok, {:polygon, unwrap(patch.vertices, vertices)}}

  defp patch_geometry({:polygon, _vertices}, _patch),
    do: {:error, "center_lat, center_lng and radius_m can only be changed on a circle safe zone"}

  # `option.unwrap`: only `nil` falls back, so a patch can set `false`.
  defp unwrap(nil, default), do: default
  defp unwrap(value, _default), do: value

  @doc """
  Whether an update invalidates the stored inside/outside state of the zone:
  it moved, was resized or reshaped, or was switched on or off. The next
  point is then treated like the first point after zone creation (state
  recorded, no alert), instead of raising an alert for a boundary the pet
  never crossed.
  """
  @spec resets_state?(t(), t()) :: boolean()
  def resets_state?(before, later),
    do: before.geometry !== later.geometry or before.active !== later.active

  defp validate_radius(radius_m) do
    if radius_m > 0.0 and radius_m <= @max_radius_m,
      do: {:ok, radius_m},
      else:
        {:error,
         "radius_m must be greater than 0 and at most " <>
           Integer.to_string(round(@max_radius_m))}
  end

  @doc """
  Circles carry `center_lat`, `center_lng` and `radius_m`; polygons carry
  `vertices` (a closed ring of `{"lat", "lng"}` objects) instead.
  """
  @spec to_json(t()) :: Jason.OrderedObject.t()
  def to_json(zone) do
    geometry =
      case zone.geometry do
        {:circle, center_lat, center_lng, radius_m} ->
          [
            {"shape", shape_to_string(:circle)},
            {"center_lat", center_lat},
            {"center_lng", center_lng},
            {"radius_m", radius_m}
          ]

        {:polygon, vertices} ->
          [
            {"shape", shape_to_string(:polygon)},
            {"vertices", Enum.map(vertices, &Polygon.vertex_to_json/1)}
          ]
      end

    Jason.OrderedObject.new(
      [{"id", zone.id}, {"device_id", zone.device_id}, {"name", zone.name}] ++
        geometry ++
        [{"active", zone.active}, {"created_at", Time.to_rfc3339(zone.created_at)}]
    )
  end
end
