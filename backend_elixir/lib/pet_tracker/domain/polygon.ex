defmodule PetTracker.Domain.Polygon do
  @moduledoc """
  Polygon safe zone rings: validation, antimeridian handling, WKT, and a
  planar point-in-polygon test. A port of the Gleam backend's
  `pet_tracker/domain/polygon.gleam`.

  A ring is a list of vertices whose last entry repeats the first one. It is
  validated in planar longitude/latitude coordinates. A ring crosses the
  antimeridian when one of its edges joins longitudes more than 180 degrees
  apart: on the sphere that edge takes the short way across ±180. Such a ring
  is validated after shifting every negative longitude by +360, which turns it
  into one compact shape around 180 (the same shift PostGIS
  `ST_ShiftLongitude` applies).

  Floats are only ever compared with `<`, `>`, `<=` and `>=`, never with
  `==`/`===`: like Gleam's `==` on OTP 27+, `===` distinguishes `0.0` from
  `-0.0`, and an orientation test can yield either. `float.min`/`float.max`
  are reproduced exactly (`fmin/2`, `fmax/2`) rather than with
  `Kernel.min/2`/`max/2`, which return the other zero on a tie.
  """

  alias PetTracker.Domain.{Decode, Validation}

  @min_vertices 4
  @max_vertices 256
  @min_area 1.0e-12
  @max_longitude_span 180.0

  @enforce_keys [:vertices, :points, :min_x, :max_x]
  defstruct @enforce_keys

  @typedoc "A ring vertex, in degrees."
  @type vertex :: %{lat: float(), lng: float()}

  # `x` is the longitude, shifted to 0..360 when the ring crosses the
  # antimeridian, and `y` the latitude.
  @typep point :: {float(), float()}

  @typedoc """
  A validated ring: `vertices` as submitted (closing vertex included), the
  same ring as planar `points`, and the range of their `x`.
  """
  @opaque t :: %__MODULE__{
            vertices: [vertex()],
            points: [point()],
            min_x: float(),
            max_x: float()
          }

  @doc "At least 3 distinct vertices plus the closing vertex."
  @spec min_vertices() :: pos_integer()
  def min_vertices, do: @min_vertices

  @doc "Upper bound on the number of entries, closing vertex included."
  @spec max_vertices() :: pos_integer()
  def max_vertices, do: @max_vertices

  @doc "Smallest accepted shoelace area, in square degrees."
  @spec min_area() :: float()
  def min_area, do: @min_area

  @doc """
  Maximum longitude span (exclusive), in degrees. A wider ring is ambiguous
  on a sphere: it could mean either hemisphere.
  """
  @spec max_longitude_span() :: float()
  def max_longitude_span, do: @max_longitude_span

  @doc """
  Validate a ring:

  - between `min_vertices/0` and `max_vertices/0` entries, each with a
    latitude in [-90, 90] and a longitude in [-180, 180];
  - closed: the last vertex repeats the first one;
  - less than `max_longitude_span/0` degrees of longitude wide;
  - no vertex repeated, apart from the closing one (no zero-length edges, no
    figure-8 pinched at a shared vertex);
  - simple: no two edges cross, touch, or overlap, except that consecutive
    edges share their common vertex;
  - a shoelace area above `min_area/0` (no collinear rings or slivers).

  Crossings are checked before the area so that a symmetric bowtie, whose
  signed lobes cancel out, is reported as self-intersecting.
  """
  @spec validate([vertex()]) :: {:ok, t()} | {:error, String.t()}
  def validate(vertices) do
    count = length(vertices)

    cond do
      count < @min_vertices ->
        {:error,
         "vertices must have at least 4 entries: 3 distinct vertices and the first one repeated at the end to close the ring"}

      count > @max_vertices ->
        {:error, "vertices must have at most " <> Integer.to_string(@max_vertices) <> " entries"}

      true ->
        validate_ring(vertices)
    end
  end

  defp validate_ring(vertices) do
    with :ok <- check_ranges(vertices),
         :ok <- check_closed(vertices) do
      points = planar(vertices)
      {min_x, max_x} = x_range(points)

      if max_x - min_x >= @max_longitude_span do
        {:error, "polygon must span less than 180 degrees of longitude"}
      else
        with :ok <- check_repeats(points),
             :ok <- check_edges(points, true),
             :ok <- check_area(points),
             :ok <- check_edges(points, false) do
          {:ok, %__MODULE__{vertices: vertices, points: points, min_x: min_x, max_x: max_x}}
        end
      end
    end
  end

  @doc "The validated ring, closing vertex included."
  @spec vertices(t()) :: [vertex()]
  def vertices(%__MODULE__{vertices: vertices}), do: vertices

  @doc """
  Whether a closed ring has an edge across the antimeridian, i.e. one whose
  longitudes are more than 180 degrees apart.
  """
  @spec crosses_antimeridian?([vertex()]) :: boolean()
  def crosses_antimeridian?(vertices) do
    vertices
    |> window_by_2()
    |> Enum.any?(fn {a, b} -> abs(b.lng - a.lng) > 180.0 end)
  end

  @doc """
  Whether a point lies inside the polygon or on its boundary.

  Edges are straight lines in (shifted) longitude/latitude, so near an edge
  the answer can differ by a few centimetres from PostGIS, whose geography
  edges are great-circle arcs.
  """
  @spec contains?(t(), float(), float()) :: boolean()
  def contains?(%__MODULE__{} = polygon, lat, lng) do
    # The ring is less than 180 degrees wide, so at most one of these lies
    # within its longitude range.
    candidate =
      Enum.find([lng, lng + 360.0, lng - 360.0], fn x ->
        x >= polygon.min_x and x <= polygon.max_x
      end)

    case candidate do
      nil ->
        false

      x ->
        point = {x, lat}
        edges = window_by_2(polygon.points)

        Enum.any?(edges, fn {a, b} -> on_edge?(a, b, point) end) or
          rem(Enum.count(edges, fn {a, b} -> crosses_ray?(a, b, point) end), 2) == 1
    end
  end

  @doc """
  The ring as WKT, `POLYGON((lng lat, ...))`, in submitted coordinates.
  `Validation.float_to_string/1` prints the shortest representation that
  reads back as the same float, and PostGIS accepts its exponent notation.
  """
  @spec to_wkt([vertex()]) :: String.t()
  def to_wkt(vertices) do
    coordinates =
      Enum.map_join(vertices, ", ", fn vertex ->
        Validation.float_to_string(vertex.lng) <> " " <> Validation.float_to_string(vertex.lat)
      end)

    "POLYGON((" <> coordinates <> "))"
  end

  @doc """
  Bring a longitude back into [-180, 180], e.g. one read from a shifted
  geometry.
  """
  @spec normalize_longitude(float()) :: float()
  def normalize_longitude(lng) when lng > 180.0, do: lng - 360.0
  def normalize_longitude(lng) when lng < -180.0, do: lng + 360.0
  def normalize_longitude(lng), do: lng

  @doc "Decode a `{\"lat\", \"lng\"}` object (`vertex_decoder` in Gleam)."
  @spec decode_vertex(term()) :: Decode.result(vertex())
  def decode_vertex(json) do
    with {:ok, lat} <- Decode.field(json, "lat", &Decode.number/1),
         {:ok, lng} <- Decode.field(json, "lng", &Decode.number/1) do
      {:ok, %{lat: lat, lng: lng}}
    end
  end

  @spec vertex_to_json(vertex()) :: Jason.OrderedObject.t()
  def vertex_to_json(vertex) do
    Jason.OrderedObject.new([{"lat", vertex.lat}, {"lng", vertex.lng}])
  end

  # Validation steps -------------------------------------------------------

  defp field(index), do: "vertices[" <> Integer.to_string(index) <> "]"

  defp check_ranges(vertices) do
    vertices
    |> Enum.with_index()
    |> try_each(fn {vertex, index} ->
      with {:ok, _} <- Validation.latitude(vertex.lat, field(index) <> ".lat"),
           {:ok, _} <- Validation.longitude(vertex.lng, field(index) <> ".lng") do
        :ok
      end
    end)
  end

  defp check_closed(vertices) do
    first = List.first(vertices)
    last = List.last(vertices)

    if same?(first.lat, last.lat) and same?(first.lng, last.lng),
      do: :ok,
      else:
        {:error, "vertices must form a closed ring: the last vertex must repeat the first one"}
  end

  defp planar(vertices) do
    shift = crosses_antimeridian?(vertices)

    Enum.map(vertices, fn vertex ->
      if shift and vertex.lng < 0.0,
        do: {vertex.lng + 360.0, vertex.lat},
        else: {vertex.lng, vertex.lat}
    end)
  end

  defp x_range([]), do: {0.0, 0.0}

  defp x_range([{first_x, _} | rest]) do
    Enum.reduce(rest, {first_x, first_x}, fn {x, _}, {low, high} ->
      {fmin(low, x), fmax(high, x)}
    end)
  end

  # Repeats are found in planar coordinates, where longitudes -180 and 180 of
  # a ring across the antimeridian coincide like they do on the sphere.
  defp check_repeats(points) do
    indexed = points |> Enum.with_index() |> Enum.map(fn {point, index} -> {index, point} end)

    consecutive =
      indexed
      |> window_by_2()
      |> try_each(fn {{_, previous}, {index, point}} ->
        if same_point?(previous, point),
          do: {:error, field(index) <> " repeats the previous vertex"},
          else: :ok
      end)

    with :ok <- consecutive do
      # The open ring: every vertex but the closing one.
      find_repeat(Enum.take(indexed, length(indexed) - 1))
    end
  end

  defp find_repeat([]), do: :ok

  defp find_repeat([{index, point} | rest]) do
    case Enum.find(rest, fn {_, other} -> same_point?(other, point) end) do
      {repeat, _} ->
        {:error,
         field(repeat) <>
           " repeats " <> field(index) <> ": a ring may only meet itself at its closing vertex"}

      nil ->
        find_repeat(rest)
    end
  end

  defp check_area(points) do
    if abs(signed_area(points)) > @min_area,
      do: :ok,
      else:
        {:error, "polygon must enclose a non-zero area: its vertices are collinear or nearly so"}
  end

  # Shoelace formula, relative to the first vertex to limit rounding when
  # shifted longitudes are close to 180 or 360.
  defp signed_area([]), do: 0.0

  defp signed_area([{ox, oy} | _] = points) do
    twice =
      points
      |> window_by_2()
      |> Enum.reduce(0.0, fn {{ax, ay}, {bx, by}}, sum ->
        sum + (ax - ox) * (by - oy) - (bx - ox) * (ay - oy)
      end)

    twice / 2.0
  end

  # With `proper_only`, only report edges that cross each other; otherwise
  # also report touching or overlapping edges and rings that fold back onto
  # themselves at a vertex.
  defp check_edges(points, proper_only) do
    edges =
      points
      |> window_by_2()
      |> Enum.with_index()
      |> Enum.map(fn {{a, b}, index} -> %{index: index, a: a, b: b} end)

    check_edge_pairs(edges, length(edges) - 1, proper_only)
  end

  defp check_edge_pairs([], _last, _proper_only), do: :ok

  defp check_edge_pairs([edge | rest], last, proper_only) do
    with :ok <- try_each(rest, &check_pair(edge, &1, last, proper_only)) do
      check_edge_pairs(rest, last, proper_only)
    end
  end

  # `edge` comes before `other` in the ring. Consecutive edges (including the
  # last and the first) share a vertex, so they only conflict when they
  # overlap.
  defp check_pair(edge, other, last, proper_only) do
    consecutive = other.index == edge.index + 1
    wraps = edge.index == 0 and other.index == last

    cond do
      consecutive and proper_only ->
        :ok

      wraps and proper_only ->
        :ok

      consecutive ->
        check_fold(edge.a, edge.b, other.b, other.index)

      wraps ->
        check_fold(other.a, edge.a, edge.b, 0)

      true ->
        case {classify(edge.a, edge.b, other.a, other.b), proper_only} do
          {:disjoint, _} -> :ok
          {:touching, true} -> :ok
          {:crossing, _} -> {:error, edge_message(edge, other, "crosses")}
          {:touching, false} -> {:error, edge_message(edge, other, "touches")}
        end
    end
  end

  # Consecutive edges `previous -> shared -> next` overlap when the ring turns
  # back by 180 degrees at `shared`.
  defp check_fold({px, py} = previous, {sx, sy} = shared, {nx, ny} = next, index) do
    collinear = sign(orientation(previous, shared, next)) == 0
    backwards = (sx - px) * (nx - sx) + (sy - py) * (ny - sy) < 0.0

    if collinear and backwards,
      do:
        {:error,
         "polygon must not self-intersect: the ring folds back on itself at " <> field(index)},
      else: :ok
  end

  defp edge_message(edge, other, verb) do
    "polygon must not self-intersect: the edge from " <>
      field(edge.index) <>
      " to " <>
      field(edge.index + 1) <>
      " " <>
      verb <> " the edge from " <> field(other.index) <> " to " <> field(other.index + 1)
  end

  # Planar geometry --------------------------------------------------------

  defp classify(p1, p2, p3, p4) do
    d1 = sign(orientation(p3, p4, p1))
    d2 = sign(orientation(p3, p4, p2))
    d3 = sign(orientation(p1, p2, p3))
    d4 = sign(orientation(p1, p2, p4))

    if d1 * d2 < 0 and d3 * d4 < 0 do
      :crossing
    else
      touching =
        (d1 == 0 and within?(p3, p4, p1)) or
          (d2 == 0 and within?(p3, p4, p2)) or
          (d3 == 0 and within?(p1, p2, p3)) or
          (d4 == 0 and within?(p1, p2, p4))

      if touching, do: :touching, else: :disjoint
    end
  end

  # Twice the signed area of the triangle `a b c`: positive when `c` is to the
  # left of `a -> b`, zero when the three points are collinear.
  defp orientation({ax, ay}, {bx, by}, {cx, cy}),
    do: (bx - ax) * (cy - ay) - (by - ay) * (cx - ax)

  defp sign(value) when value > 0.0, do: 1
  defp sign(value) when value < 0.0, do: -1
  defp sign(_value), do: 0

  # Whether `p`, known to be collinear with `a` and `b`, lies on the segment.
  defp within?({ax, ay}, {bx, by}, {px, py}) do
    px >= fmin(ax, bx) and px <= fmax(ax, bx) and py >= fmin(ay, by) and py <= fmax(ay, by)
  end

  defp on_edge?(a, b, p), do: sign(orientation(a, b, p)) == 0 and within?(a, b, p)

  # Whether the edge crosses the ray from `p` towards +x (half-open in y, so a
  # vertex on the ray is counted once).
  defp crosses_ray?({ax, ay}, {bx, by}, {px, py}) do
    if ay > py != by > py,
      do: px < ax + (py - ay) * (bx - ax) / (by - ay),
      else: false
  end

  # `a <=. b && a >=. b`: `0.0` and `-0.0` are the same.
  defp same?(a, b), do: a <= b and a >= b

  defp same_point?({ax, ay}, {bx, by}), do: same?(ax, bx) and same?(ay, by)

  # Gleam's `float.min`/`float.max`: the second argument on a tie.
  defp fmin(a, b), do: if(a < b, do: a, else: b)
  defp fmax(a, b), do: if(a > b, do: a, else: b)

  # Gleam's `list.window_by_2`: every pair of consecutive elements.
  defp window_by_2(list), do: Enum.zip(list, Enum.drop(list, 1))

  # Gleam's `list.try_each`: the first error, or `:ok`.
  defp try_each(list, fun) do
    Enum.reduce_while(list, :ok, fn item, :ok ->
      case fun.(item) do
        :ok -> {:cont, :ok}
        {:error, _} = error -> {:halt, error}
      end
    end)
  end
end
