defmodule InternetOfDogs.HttpClient do
  @moduledoc """
  Outgoing HTTP POST requests through OTP's built-in `:httpc` (inets) and
  `:ssl`, used by the alert delivery worker to send webhooks and Web Push
  messages. No third-party HTTP client or NIF is involved. Ported from the
  original Gleam backend's HTTP client and its Erlang FFI.

  - Requests use their own `httpc` profile, `:internet_of_dogs_delivery`, so its
    connection pool and options belong to this application alone, with
    cookies disabled: receivers never get to set cookies on later
    deliveries.
  - Redirects are never followed (`autoredirect: false`): a receiver must
    not be able to bounce a signed request to another host, such as an
    internal address the URL validation would have refused.
  - A request is sent once (`autoretry: 0`). By default `httpc` waits and
    resends a `503` that has a short `Retry-After` by itself, and reports
    one with a longer `Retry-After` as a timeout; the delivery worker must
    see every response, because it counts attempts and schedules the retry.
  - HTTPS peers are verified against the operating system's CA store
    (`:public_key.cacerts_get/0`, through
    `:httpc.ssl_verify_host_options/1`), with hostname checking. If no CA
    store is available, HTTPS requests fail rather than going out
    unverified.

  The worker takes a `t:sender/0` function instead of calling `send/2`
  directly, so tests drive the whole delivery pipeline against an in-memory
  receiver without sockets.
  """

  # `send/2` is this module's own function (the Gleam `http_client.send`).
  import Kernel, except: [send: 2]

  @profile :internet_of_dogs_delivery
  @default_timeout_ms 10_000

  @typedoc """
  A request the delivery worker wants to make. Header names are lowercase;
  `content-type` goes in `content_type`, not in `headers`.
  """
  @type request :: %{
          url: String.t(),
          headers: [{String.t(), String.t()}],
          content_type: String.t(),
          body: binary()
        }

  @typedoc "A response from a receiver. Header names are lowercase."
  @type response :: %{status: integer(), headers: [{String.t(), String.t()}], body: binary()}

  @typedoc """
  Sends a request: the response, whatever its status, or a transport error
  (DNS, connection, TLS, timeout) as a readable message.
  """
  @type sender :: (request() -> {:ok, response()} | {:error, String.t()})

  @doc "How long a delivery request may take, connection included."
  @spec default_timeout_ms() :: pos_integer()
  def default_timeout_ms, do: @default_timeout_ms

  @doc "The `httpc` profile deliveries go through."
  @spec profile() :: atom()
  def profile, do: @profile

  @doc "The sender used in production: `send/2` with `default_timeout_ms/0`."
  @spec sender() :: sender()
  def sender, do: &send(&1, @default_timeout_ms)

  @doc "Send a request with `httpc`, waiting at most `timeout_ms`."
  @spec send(request(), pos_integer()) :: {:ok, response()} | {:error, String.t()}
  def send(request, timeout_ms) do
    :ok = ensure_started()

    httpc_request = {
      :erlang.binary_to_list(request.url),
      for(
        {name, value} <- request.headers,
        do: {to_charlist_bytes(name), to_charlist_bytes(value)}
      ),
      :erlang.binary_to_list(request.content_type),
      request.body
    }

    http_options = [
      timeout: timeout_ms,
      connect_timeout: min(timeout_ms, 5000),
      autoredirect: false,
      autoretry: 0
    ]

    http_options = http_options ++ ssl_options(request.url)
    options = [body_format: :binary, full_result: true]

    case :httpc.request(:post, httpc_request, http_options, options, @profile) do
      {:ok, {{_version, status, _reason}, headers, body}} ->
        {:ok, %{status: status, headers: Enum.map(headers, &normalise_header/1), body: body}}

      {:error, reason} ->
        {:error, describe(reason)}
    end
  catch
    :throw, {:no_ca_store, detail} ->
      {:error, "no CA certificate store available: " <> detail}

    kind, reason ->
      {:error, describe({kind, reason})}
  end

  @doc "The first value of a response header (`name` in lowercase)."
  @spec header(response(), String.t()) :: {:ok, String.t()} | :error
  def header(response, name) do
    case List.keyfind(response.headers, name, 0) do
      {_, value} -> {:ok, value}
      nil -> :error
    end
  end

  @doc "A short, printable excerpt of a response body for error messages."
  @spec body_excerpt(response()) :: String.t()
  def body_excerpt(response) do
    if String.valid?(response.body) do
      case response.body |> InternetOfDogs.Domain.Validation.trim() |> :string.slice(0, 200) do
        binary when is_binary(binary) -> binary
        chardata -> :unicode.characters_to_binary(chardata)
      end
    else
      ""
    end
  end

  defp ensure_started do
    {:ok, _} = Application.ensure_all_started(:inets)
    {:ok, _} = Application.ensure_all_started(:ssl)

    case :inets.start(:httpc, profile: @profile) do
      {:ok, _pid} -> configure()
      {:error, {:already_started, _pid}} -> :ok
    end
  end

  # Receivers never get to set cookies on later deliveries.
  defp configure, do: :httpc.set_options([cookies: :disabled], @profile)

  # HTTPS: verify the peer certificate chain and host name.
  # `ssl_verify_host_options` (OTP 25+) reads the system CA store and matches
  # wildcard host names. Plain HTTP (allowed only when insecure delivery URLs
  # are enabled) needs no TLS options.
  defp ssl_options(url) do
    case url |> binary_part(0, min(8, byte_size(url))) |> :string.lowercase() do
      "https://" ->
        try do
          [ssl: :httpc.ssl_verify_host_options(true)]
        catch
          _kind, error -> throw({:no_ca_store, describe(error)})
        end

      _ ->
        []
    end
  end

  # Header names and values go to httpc as byte lists, like the Gleam FFI's
  # `binary_to_list/1`.
  defp to_charlist_bytes(binary), do: :erlang.binary_to_list(binary)

  defp normalise_header({name, value}) do
    {:string.lowercase(:unicode.characters_to_binary(name)), :unicode.characters_to_binary(value)}
  end

  defp describe(reason), do: :unicode.characters_to_binary(:io_lib.format(~c"~0p", [reason]))
end
