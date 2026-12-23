defmodule InternetOfDogs.Domain.QueryParamsTest do
  @moduledoc """
  Tests for `InternetOfDogs.Domain.QueryParams`: the filters of the read
  endpoints, then, under "Query strings", `QueryParams.from_query_string/1`,
  which decodes a raw query string with `uri_string:dissect_query/1`.
  """

  use ExUnit.Case, async: true

  alias InternetOfDogs.Domain.{QueryParams, Time}

  test "history defaults" do
    assert QueryParams.parse_history([]) ===
             {:ok, %{from: nil, to: nil, limit: QueryParams.default_history_limit()}}
  end

  test "history with range and limit" do
    assert QueryParams.parse_history([
             {"from", "2026-01-01T00:00:00Z"},
             {"to", "2026-01-01T01:00:00Z"},
             {"limit", "10"}
           ]) ===
             {:ok,
              %{
                from: Time.from_unix_seconds(1_767_225_600),
                to: Time.from_unix_seconds(1_767_229_200),
                limit: 10
              }}
  end

  test "history allows equal bounds" do
    assert {:ok, _} =
             QueryParams.parse_history([
               {"from", "2026-01-01T00:00:00Z"},
               {"to", "2026-01-01T00:00:00Z"}
             ])
  end

  test "history rejects inverted range" do
    assert QueryParams.parse_history([
             {"from", "2026-01-02T00:00:00Z"},
             {"to", "2026-01-01T00:00:00Z"}
           ]) === {:error, "from must be earlier than or equal to to"}
  end

  test "history rejects invalid timestamps" do
    assert {:error, _} = QueryParams.parse_history([{"from", "yesterday"}])
    assert {:error, _} = QueryParams.parse_history([{"to", ""}])
    # A '+' in an unencoded query string arrives as a space.
    assert {:error, _} = QueryParams.parse_history([{"from", "2026-01-01T00:00:00 00:00"}])
  end

  test "history limit bounds" do
    assert {:ok, %{limit: 1}} = QueryParams.parse_history([{"limit", "1"}])
    assert {:ok, %{limit: 5000}} = QueryParams.parse_history([{"limit", "5000"}])

    assert QueryParams.parse_history([{"limit", "0"}]) ===
             {:error, "limit must be an integer between 1 and 5000"}

    assert {:error, _} = QueryParams.parse_history([{"limit", "5001"}])
    assert {:error, _} = QueryParams.parse_history([{"limit", "-3"}])
    assert {:error, _} = QueryParams.parse_history([{"limit", "abc"}])
    assert {:error, _} = QueryParams.parse_history([{"limit", "10.5"}])
  end

  test "alerts limit" do
    assert QueryParams.parse_alerts_limit([]) === {:ok, QueryParams.default_alerts_limit()}
    assert QueryParams.parse_alerts_limit([{"limit", "500"}]) === {:ok, 500}

    assert QueryParams.parse_alerts_limit([{"limit", "501"}]) ===
             {:error, "limit must be an integer between 1 and 500"}

    assert {:error, _} = QueryParams.parse_alerts_limit([{"limit", "0"}])
  end

  # Community map ----------------------------------------------------------------

  test "community defaults" do
    assert QueryParams.parse_community([]) ===
             {:ok,
              %{
                lost_only: false,
                limit: QueryParams.default_community_limit(),
                area: :anywhere
              }}
  end

  test "community lost only and limit" do
    assert QueryParams.parse_community([{"lost_only", "true"}, {"limit", "5"}]) ===
             {:ok, %{lost_only: true, limit: 5, area: :anywhere}}

    assert QueryParams.parse_community([{"lost_only", "false"}]) |> result_map_lost_only() ===
             {:ok, false}

    assert QueryParams.parse_community([{"lost_only", "yes"}]) ===
             {:error, "lost_only must be true or false"}

    assert QueryParams.parse_community([{"limit", "0"}]) ===
             {:error, "limit must be an integer between 1 and 500"}

    assert QueryParams.parse_community([{"limit", "501"}]) ===
             {:error, "limit must be an integer between 1 and 500"}
  end

  defp result_map_lost_only({:ok, query}), do: {:ok, query.lost_only}
  defp result_map_lost_only({:error, message}), do: {:error, message}

  test "community bounding box" do
    assert QueryParams.parse_community([
             {"min_lat", "-34.7"},
             {"max_lat", "-34.5"},
             {"min_lng", "-58.5"},
             {"max_lng", "-58"}
           ]) ===
             {:ok,
              %{
                lost_only: false,
                limit: 200,
                area: {:bounding_box, -34.7, -34.5, -58.5, -58.0}
              }}
  end

  test "community bounding box errors" do
    box = [
      {"min_lat", "-34.7"},
      {"max_lat", "-34.5"},
      {"min_lng", "-58.5"},
      {"max_lng", "-58.0"}
    ]

    assert QueryParams.parse_community(Enum.drop(box, 1)) ===
             {:error, "min_lat is required together with min_lat, max_lat, min_lng and max_lng"}

    assert QueryParams.parse_community([{"min_lat", "x"} | Enum.drop(box, 1)]) ===
             {:error, "min_lat must be a number"}

    # Too large for a float, in integer and in decimal notation.
    for huge <- [String.duplicate("9", 400), "-" <> String.duplicate("9", 400), "1.0e999"] do
      assert QueryParams.parse_community([{"min_lat", huge} | Enum.drop(box, 1)]) ===
               {:error, "min_lat must be a number"}
    end

    assert QueryParams.parse_community([{"min_lat", "-91"} | Enum.drop(box, 1)]) ===
             {:error, "min_lat must be between -90.0 and 90.0"}

    assert QueryParams.parse_community([
             {"min_lat", "-34.5"},
             {"max_lat", "-34.7"} | Enum.drop(box, 2)
           ]) === {:error, "min_lat must be less than or equal to max_lat"}

    assert QueryParams.parse_community([
             {"min_lng", "-58.0"},
             {"max_lng", "-58.5"} | Enum.take(box, 2)
           ]) === {:error, "min_lng must be less than or equal to max_lng"}

    assert QueryParams.parse_community([{"max_lng", "181"} | Enum.take(box, 3)]) ===
             {:error, "max_lng must be between -180.0 and 180.0"}
  end

  test "community circle" do
    assert QueryParams.parse_community([
             {"lat", "-34.6"},
             {"lng", "-58.4"},
             {"radius_m", "1500"}
           ]) ===
             {:ok, %{lost_only: false, limit: 200, area: {:circle, -34.6, -58.4, 1500.0}}}

    assert QueryParams.parse_community([{"lat", "-34.6"}, {"lng", "-58.4"}]) ===
             {:error, "radius_m is required together with lat, lng and radius_m"}

    assert QueryParams.parse_community([
             {"lat", "-34.6"},
             {"lng", "-58.4"},
             {"radius_m", "0"}
           ]) === {:error, "radius_m must be greater than 0 and at most 100000 metres"}

    assert QueryParams.parse_community([
             {"lat", "-34.6"},
             {"lng", "-58.4"},
             {"radius_m", "100000.5"}
           ]) === {:error, "radius_m must be greater than 0 and at most 100000 metres"}
  end

  test "community spatial filters are exclusive" do
    assert QueryParams.parse_community([{"lat", "1"}, {"min_lat", "1"}]) ===
             {:error,
              "Use either min_lat, max_lat, min_lng and max_lng, or lat, lng and radius_m, not both"}
  end

  # Query strings ----------------------------------------------------------------

  test "community reports defaults" do
    assert QueryParams.parse_community_reports([]) ===
             {:ok, %{kind: nil, limit: 200, area: :anywhere}}
  end

  test "community reports kind, limit and bounding box" do
    assert QueryParams.parse_community_reports([
             {"kind", "found"},
             {"limit", "5"},
             {"min_lat", "-34.7"},
             {"max_lat", "-34.5"},
             {"min_lng", "-58.5"},
             {"max_lng", "-58"}
           ]) ===
             {:ok, %{kind: :found, limit: 5, area: {:bounding_box, -34.7, -34.5, -58.5, -58.0}}}

    assert {:ok, %{kind: :lost}} = QueryParams.parse_community_reports([{"kind", "lost"}])
  end

  test "community reports errors" do
    for kind <- ["", "all"] do
      assert QueryParams.parse_community_reports([{"kind", kind}]) ===
               {:error, "kind must be one of: lost, found"}
    end

    for limit <- ["0", "201", "x"] do
      assert QueryParams.parse_community_reports([{"limit", limit}]) ===
               {:error, "limit must be an integer between 1 and 200"}
    end

    # Across the antimeridian: two requests.
    assert QueryParams.parse_community_reports([
             {"min_lat", "-18"},
             {"max_lat", "-16"},
             {"min_lng", "176"},
             {"max_lng", "-178"}
           ]) === {:error, "min_lng must be less than or equal to max_lng"}

    assert QueryParams.parse_community_reports([{"max_lat", "1"}]) ===
             {:error, "min_lat is required together with min_lat, max_lat, min_lng and max_lng"}
  end

  test "query string pairs keep their order and repeats" do
    assert QueryParams.from_query_string("") === []

    assert QueryParams.from_query_string("limit=5&lost_only=true&limit=6") ===
             [{"limit", "5"}, {"lost_only", "true"}, {"limit", "6"}]

    # The first of repeated keys wins.
    assert QueryParams.parse_alerts_limit(QueryParams.from_query_string("limit=5&limit=600")) ===
             {:ok, 5}

    assert QueryParams.from_query_string("a=b=c") === [{"a", "b=c"}]
  end

  test "query strings are percent decoded" do
    assert QueryParams.from_query_string("city=%C3%B6rebro&x=%20y%2Bz&k%3Dy=v%26w") ===
             [{"city", "örebro"}, {"x", " y+z"}, {"k=y", "v&w"}]

    assert QueryParams.parse_history(
             QueryParams.from_query_string("from=2026-01-01T00:00:00%2B00:00")
           ) === {:ok, %{from: Time.from_unix_seconds(1_767_225_600), to: nil, limit: 500}}
  end

  test "a query string that cannot be parsed has no parameters, whatever its bytes" do
    # Percent sequences that are not hex digits or do not decode to UTF-8.
    assert QueryParams.from_query_string("limit=%zz") === []
    assert QueryParams.from_query_string("q=%FF&limit=5") === []
    # Inputs `uri_string:dissect_query/1` raises on instead of refusing.
    assert QueryParams.from_query_string("&#") === []
    assert QueryParams.from_query_string(<<"q=", 0xFF>>) === []
    assert QueryParams.parse_alerts_limit(QueryParams.from_query_string("&#")) === {:ok, 50}
  end

  test "plus decodes to a space" do
    assert QueryParams.from_query_string("a+b=c+d") === [{"a b", "c d"}]
    # So an unencoded RFC 3339 offset is rejected.
    assert QueryParams.from_query_string("from=2026-01-01T00:00:00+00:00") ===
             [{"from", "2026-01-01T00:00:00 00:00"}]

    assert {:error, _} =
             QueryParams.parse_history(
               QueryParams.from_query_string("from=2026-01-01T00:00:00+00:00")
             )
  end

  test "keys without a value are empty" do
    assert QueryParams.from_query_string("lost_only&limit=5") ===
             [{"lost_only", ""}, {"limit", "5"}]

    assert QueryParams.from_query_string("a=&=b&&c") ===
             [{"a", ""}, {"", "b"}, {"", ""}, {"c", ""}]

    assert QueryParams.parse_community(QueryParams.from_query_string("lost_only")) ===
             {:error, "lost_only must be true or false"}
  end

  test "malformed query strings have no parameters" do
    assert QueryParams.from_query_string("limit=5&a=%zz") === []
    assert QueryParams.from_query_string("limit=5&a=%FF") === []
    # So their filters fall back to the defaults.
    assert QueryParams.parse_alerts_limit(QueryParams.from_query_string("limit=5&a=%zz")) ===
             {:ok, 50}
  end
end
