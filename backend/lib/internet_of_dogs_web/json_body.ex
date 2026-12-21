defmodule InternetOfDogsWeb.JsonBody do
  @moduledoc """
  Reads and decodes a JSON request body exactly like the original Gleam
  backend's `web.require_json`:

  1. `Content-Type` must be `application/json`, optionally followed by
     `;` and parameters (compared exactly, as wisp does), else `415` with
     `accept: application/json`;
  2. the body must fit in 8,000,000 bytes (wisp's default), else `413`;
  3. it must be valid JSON, else `400` `Request body must be valid JSON`;
  4. it must decode with the given decoder, else `400` with the decoder's
     first problem (`InternetOfDogs.Domain.Decode.describe/1`).
  """

  import Plug.Conn

  alias InternetOfDogs.Domain.Decode
  alias InternetOfDogsWeb.Responses

  @max_body_bytes 8_000_000
  @read_chunk_bytes 1_000_000
  @expected_content_type "application/json"

  @doc """
  `{:ok, conn, value}` with the decoded body, or `{:halt, conn}` with the
  error response already sent.

  `:max_body_bytes` overrides the 8,000,000-byte limit (tests only, like
  `wisp.set_max_body_size`).
  """
  @spec read(Plug.Conn.t(), (term() -> Decode.result(value)), keyword()) ::
          {:ok, Plug.Conn.t(), value} | {:halt, Plug.Conn.t()}
        when value: var
  def read(conn, decoder, opts \\ []) do
    max_body_bytes = Keyword.get(opts, :max_body_bytes, @max_body_bytes)

    with :ok <- check_content_type(conn) do
      case read_all(conn, max_body_bytes) do
        {:ok, body, conn} -> decode(conn, body, decoder)
        {:too_large, _conn} = error -> {:halt, error_response(conn, error)}
      end
    else
      error -> {:halt, error_response(conn, error)}
    end
  end

  # Errors after the body was read answer with the `conn` that read it, so
  # the adapter knows the body is consumed.
  defp decode(conn, body, decoder) do
    with {:ok, json} <- parse(body),
         {:ok, value} <- decoder.(json) do
      {:ok, conn, value}
    else
      error -> {:halt, error_response(conn, error)}
    end
  end

  defp error_response(conn, :unsupported_media_type) do
    conn
    |> put_resp_header("accept", @expected_content_type)
    |> Responses.error(415, "Unsupported media type")
  end

  defp error_response(_conn, {:too_large, conn}),
    do: Responses.error(conn, 413, "Request body is too large")

  defp error_response(conn, :invalid_json),
    do: Responses.bad_request(conn, "Request body must be valid JSON")

  defp error_response(conn, {:error, decode_error}),
    do: Responses.bad_request(conn, Decode.describe(decode_error))

  @doc """
  Like `read/3`, for endpoints whose body is optional (`web.optional_json`):
  the body is read first (`413` when too large); an empty body, with any or
  no content type, continues with `empty`; a non-empty body must then pass
  the `Content-Type` (`415`), JSON (`400`) and decoder (`400`) checks.
  """
  @spec read_optional(Plug.Conn.t(), (term() -> Decode.result(value)), value, keyword()) ::
          {:ok, Plug.Conn.t(), value} | {:halt, Plug.Conn.t()}
        when value: var
  def read_optional(conn, decoder, empty, opts \\ []) do
    max_body_bytes = Keyword.get(opts, :max_body_bytes, @max_body_bytes)

    case read_all(conn, max_body_bytes) do
      {:ok, "", conn} ->
        {:ok, conn, empty}

      {:ok, body, conn} ->
        case check_content_type(conn) do
          :ok -> decode(conn, body, decoder)
          error -> {:halt, error_response(conn, error)}
        end

      {:too_large, _conn} = error ->
        {:halt, error_response(conn, error)}
    end
  end

  @doc "Largest request body accepted, in bytes (wisp's default)."
  @spec max_body_bytes() :: pos_integer()
  def max_body_bytes, do: @max_body_bytes

  @doc false
  @spec content_type_ok?(String.t()) :: boolean()
  def content_type_ok?(content_type) do
    case String.split(content_type, ";", parts: 2) do
      [@expected_content_type, _params] -> true
      [@expected_content_type] -> true
      _ -> false
    end
  end

  defp check_content_type(conn) do
    case get_req_header(conn, "content-type") do
      [content_type | _] ->
        if content_type_ok?(content_type), do: :ok, else: :unsupported_media_type

      [] ->
        :unsupported_media_type
    end
  end

  defp read_all(conn, max_body_bytes) do
    read_length = min(max_body_bytes, @read_chunk_bytes)

    case read_body(conn, length: max_body_bytes, read_length: read_length) do
      {:ok, body, conn} -> {:ok, body, conn}
      {:more, _partial, conn} -> {:too_large, conn}
      # wisp reports a failed read like an oversized body.
      {:error, _reason} -> {:too_large, conn}
    end
  end

  defp parse(body) do
    case Jason.decode(body) do
      {:ok, json} -> {:ok, json}
      {:error, _} -> :invalid_json
    end
  end
end
