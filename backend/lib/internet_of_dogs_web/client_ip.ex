defmodule InternetOfDogsWeb.ClientIp do
  @moduledoc """
  The address rate limits count a visitor by.

  Without a proxy that is the peer of the connection. Behind reverse
  proxies the peer is the nearest proxy, and each of them appends the
  address it was called from to `X-Forwarded-For`, so with
  `TRUSTED_PROXY_COUNT` proxies the client is that many entries from the
  end. Entries before it were written by the client itself and are never
  used: without a trusted proxy the header is ignored altogether.

  One IPv6 customer gets at least a whole /64, so those addresses count by
  their /64.
  """

  @doc "The rate limit identity of a request behind `trusted_proxies` proxies."
  @spec key(Plug.Conn.t(), non_neg_integer()) :: :inet.ip_address()
  def key(conn, trusted_proxies), do: conn |> address(trusted_proxies) |> network()

  defp address(conn, 0), do: conn.remote_ip

  defp address(conn, trusted_proxies) do
    entry =
      conn
      |> Plug.Conn.get_req_header("x-forwarded-for")
      |> Enum.flat_map(&String.split(&1, ","))
      |> Enum.at(-trusted_proxies)

    with entry when is_binary(entry) <- entry,
         {:ok, address} <- entry |> String.trim() |> parse() do
      address
    else
      _ -> conn.remote_ip
    end
  end

  # `:inet` takes a charlist and raises on bytes that are not UTF-8.
  defp parse(entry) do
    if String.valid?(entry),
      do: entry |> String.to_charlist() |> :inet.parse_strict_address(),
      else: :error
  end

  # An IPv4 client of an IPv6 socket (`::ffff:a.b.c.d`) is the IPv4 one.
  defp network({0, 0, 0, 0, 0, 0xFFFF, high, low}),
    do: {div(high, 256), rem(high, 256), div(low, 256), rem(low, 256)}

  defp network({a, b, c, d, _, _, _, _}), do: {a, b, c, d, 0, 0, 0, 0}
  defp network(ipv4), do: ipv4
end
