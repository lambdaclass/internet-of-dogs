defmodule InternetOfDogs.OAuth.Http do
  @moduledoc """
  Requests to the OpenID providers (JWK Sets and token endpoints) through
  OTP's `:httpc` and `:ssl`, with the same hardening as
  `InternetOfDogs.HttpClient` but in their own `httpc` profile,
  `:internet_of_dogs_oauth`, so sign-ins never share connections with alert
  deliveries:

  - cookies disabled, redirects never followed (`autoredirect: false`) and
    no automatic retry of a `503` with `Retry-After` (`autoretry: 0`): a
    provider endpoint must answer itself, and the caller sees its answer;
  - HTTPS peers verified against the operating system's CA store with
    hostname checking (`:httpc.ssl_verify_host_options/1`); without a CA
    store, HTTPS requests fail rather than going out unverified;
  - a 10-second timeout (5 seconds to connect).

  Plain `http://` only ever happens with the `GOOGLE_OIDC_BASE_URL` /
  `APPLE_OIDC_BASE_URL` overrides, which production refuses.
  """

  @profile :internet_of_dogs_oauth
  @timeout_ms 10_000
  @connect_timeout_ms 5_000

  @typedoc "A response, whatever its status. Header names are lowercase."
  @type response :: %{status: integer(), headers: [{String.t(), String.t()}], body: binary()}

  @doc "The `httpc` profile sign-in requests go through."
  @spec profile() :: atom()
  def profile, do: @profile

  @doc "`GET url` with an `accept` header."
  @spec get(String.t(), String.t()) :: {:ok, response()} | {:error, String.t()}
  def get(url, accept) do
    request(:get, url, {to_charlist(url), [{~c"accept", to_charlist(accept)}]})
  end

  @doc "`POST url` with an `application/x-www-form-urlencoded` body built from `fields`."
  @spec post_form(String.t(), [{String.t(), String.t()}]) ::
          {:ok, response()} | {:error, String.t()}
  def post_form(url, fields) do
    body = URI.encode_query(fields, :www_form)

    request(
      :post,
      url,
      {to_charlist(url), [{~c"accept", ~c"application/json"}],
       ~c"application/x-www-form-urlencoded", body}
    )
  end

  @doc "The first value of a response header (`name` in lowercase)."
  @spec header(response(), String.t()) :: String.t() | nil
  def header(response, name) do
    case List.keyfind(response.headers, name, 0) do
      {_, value} -> value
      nil -> nil
    end
  end

  defp request(method, url, httpc_request) do
    :ok = ensure_started()

    http_options =
      [
        timeout: @timeout_ms,
        connect_timeout: @connect_timeout_ms,
        autoredirect: false,
        autoretry: 0
      ] ++ ssl_options(url)

    case :httpc.request(method, httpc_request, http_options, [body_format: :binary], @profile) do
      {:ok, {{_version, status, _reason}, headers, body}} ->
        {:ok, %{status: status, headers: Enum.map(headers, &normalise_header/1), body: body}}

      {:error, reason} ->
        {:error, describe(reason)}
    end
  catch
    :throw, {:no_ca_store, detail} -> {:error, "no CA certificate store available: " <> detail}
    kind, reason -> {:error, describe({kind, reason})}
  end

  defp ensure_started do
    {:ok, _} = Application.ensure_all_started(:inets)
    {:ok, _} = Application.ensure_all_started(:ssl)

    case :inets.start(:httpc, profile: @profile) do
      {:ok, _pid} -> :httpc.set_options([cookies: :disabled], @profile)
      {:error, {:already_started, _pid}} -> :ok
    end
  end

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

  defp normalise_header({name, value}) do
    {:string.lowercase(:unicode.characters_to_binary(name)), :unicode.characters_to_binary(value)}
  end

  defp describe(reason), do: :unicode.characters_to_binary(:io_lib.format(~c"~0p", [reason]))
end
