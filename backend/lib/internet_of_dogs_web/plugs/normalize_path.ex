defmodule InternetOfDogsWeb.Plugs.NormalizePath do
  @moduledoc """
  Makes the router match the same path segments as the Gleam router's
  `wisp.path_segments`:

    * `.` and `..` segments are resolved (RFC 3986 section 5.2.4), so
      `/api/v1/../health` routes like `/health`; empty segments are dropped
      (Plug already drops them);
    * segments are matched raw, without percent-decoding. Phoenix decodes
      every segment before matching (and rejects malformed escapes with
      `400`), whereas wisp compares the raw text, so `/heal%74h` and `/%zz`
      are unknown paths (`404`). Escaping `%` as `%25` here makes Phoenix's
      decoding yield the raw segment back.

  Static files are resolved from the raw `request_path`, as wisp does, so
  this rewrite never affects which file is served.
  """

  @behaviour Plug

  @impl true
  def init(opts), do: opts

  @impl true
  def call(conn, _opts),
    do: %{conn | path_info: conn.path_info |> normalize() |> Enum.map(&raw/1)}

  @doc "Resolve dot segments in a list of path segments."
  @spec normalize([String.t()]) :: [String.t()]
  def normalize(segments) do
    segments
    |> Enum.reduce([], fn
      "", acc -> acc
      ".", acc -> acc
      "..", [] -> []
      "..", [_ | acc] -> acc
      segment, acc -> [segment | acc]
    end)
    |> Enum.reverse()
  end

  defp raw(segment), do: String.replace(segment, "%", "%25")
end
