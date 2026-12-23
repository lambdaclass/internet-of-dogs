defmodule InternetOfDogsWeb.StaticFiles do
  @moduledoc """
  Serves the live map from `priv/static` under `/static`, reproducing wisp's
  `serve_static` (wisp 2.2) so headers match the original Gleam backend:

  - the path is taken from the raw request path, percent-decoded, with every
    `..` removed, and joined onto the static directory;
  - `content-type` comes from the extension with marceau's table (text types
    and JSON get `; charset=utf-8`, unknown extensions are
    `application/octet-stream`), plus `.webmanifest`, which marceau lacks;
  - `etag` is `<size hex>-<mtime hex>`; a matching `if-none-match` gets `304`;
  - `range: bytes=...` is honoured with `206`, `416` or `400`.

  Anything that is not a regular file falls through (`:not_found`).
  """

  import Plug.Conn

  alias InternetOfDogsWeb.Responses

  @prefix "static"

  # The subset of marceau's extension table a static web app plausibly uses,
  # and the web app manifest's registered type.
  @mime_types %{
    "avif" => "image/avif",
    "css" => "text/css",
    "csv" => "text/csv",
    "gif" => "image/gif",
    "htm" => "text/html",
    "html" => "text/html",
    "ico" => "image/x-icon",
    "jpeg" => "image/jpeg",
    "jpg" => "image/jpeg",
    "js" => "text/javascript",
    "json" => "application/json",
    "mjs" => "text/javascript",
    "mp3" => "audio/mpeg",
    "mp4" => "video/mp4",
    "otf" => "font/otf",
    "pdf" => "application/pdf",
    "png" => "image/png",
    "svg" => "image/svg+xml",
    "svgz" => "image/svg+xml",
    "ttf" => "font/ttf",
    "txt" => "text/plain",
    "wasm" => "application/wasm",
    "webm" => "video/webm",
    "webmanifest" => "application/manifest+json",
    "webp" => "image/webp",
    "woff" => "font/woff",
    "woff2" => "font/woff2",
    "xml" => "application/xml",
    "zip" => "application/zip"
  }

  @doc """
  Serve the file `request_path` names under `/static` from `directory`.
  Returns the sent conn, or `:not_found` when there is no such regular file.
  """
  @spec serve(Plug.Conn.t(), String.t(), String.t()) :: Plug.Conn.t() | :not_found
  def serve(conn, request_path, directory) do
    path = remove_preceding_slashes(request_path)

    if String.starts_with?(path, @prefix) do
      relative =
        path
        |> binary_part(byte_size(@prefix), byte_size(path) - byte_size(@prefix))
        |> percent_decode()
        |> case do
          {:ok, decoded} -> decoded
          :error -> path
        end
        |> String.replace("..", "")

      file = join(directory, relative)

      case File.stat(file, time: :posix) do
        {:ok, %File.Stat{type: :regular} = stat} -> send_static(conn, request_path, file, stat)
        _ -> :not_found
      end
    else
      :not_found
    end
  end

  defp send_static(conn, request_path, file, stat) do
    etag = Integer.to_string(stat.size, 16) <> "-" <> Integer.to_string(stat.mtime, 16)

    response =
      case get_req_header(conn, "if-none-match") do
        [^etag | _] ->
          %{status: 304, headers: [{"etag", etag}], file: nil}

        _ ->
          %{
            status: 200,
            headers: [{"content-type", content_type(request_path)}, {"etag", etag}],
            file: {0, :all}
          }
      end

    case get_req_header(conn, "range") do
      [range | _] -> send_range(conn, response, range, file, stat.size)
      [] -> send_response(conn, response, file)
    end
  end

  defp send_range(conn, response, raw_range, file, size) do
    case parse_range(raw_range) do
      :error ->
        Responses.error(conn, 400, "Bad request: Invalid range")

      {:ok, {offset, limit}} ->
        offset = if offset < 0, do: size + offset, else: offset
        end_invalid = limit != nil and (limit < 0 or limit >= size or limit < offset)

        if offset < 0 or offset >= size or end_invalid do
          conn
          |> put_resp_header("range", "bytes=*")
          |> Responses.error(416, "Request failed")
        else
          last = if limit, do: offset + limit - 1, else: max(size - 1, 0)

          send_response(
            conn,
            %{
              response
              | status: 206,
                # wisp checks an explicit range's length against the file size
                # as if it were an end position, so it can run past the end
                # of the file; never ask for more bytes than there are.
                file: {offset, if(limit, do: min(limit, size - offset), else: :all)},
                headers:
                  response.headers ++
                    [
                      {"accept-ranges", "bytes"},
                      {"content-range", "bytes #{offset}-#{last}/#{size}"}
                    ]
            },
            file
          )
        end
    end
  end

  defp send_response(conn, %{status: status, headers: headers, file: range}, file) do
    conn =
      Enum.reduce(headers, conn, fn {name, value}, conn -> put_resp_header(conn, name, value) end)

    case range do
      nil -> send_resp(conn, status, "")
      {offset, length} -> send_file(conn, status, file, offset, length)
    end
  end

  # `bytes=<start>-<end>`, `bytes=<start>-` or `bytes=-<tail>`: `{offset,
  # limit}` where a negative offset counts from the end. As in wisp, the limit
  # of an explicit range is its length (end - start + 1) but is checked
  # against the file size like an end position.
  defp parse_range("bytes=" <> range) do
    with [start, end_] <- String.split(range, "-", parts: 2) do
      case {start, end_} do
        {"", tail} ->
          with {:ok, tail} <- parse_int(tail), do: {:ok, {-tail, nil}}

        {start, ""} ->
          with {:ok, offset} <- parse_int(start), do: {:ok, {offset, nil}}

        {start, end_} ->
          with {:ok, offset} <- parse_int(start),
               {:ok, last} <- parse_int(end_),
               do: {:ok, {offset, last - offset + 1}}
      end
    else
      _ -> :error
    end
  end

  defp parse_range(_), do: :error

  defp parse_int(value), do: InternetOfDogs.Domain.Validation.parse_int(value)

  defp content_type(request_path) do
    extension = request_path |> String.split(".") |> List.last()

    case Map.get(@mime_types, extension, "application/octet-stream") do
      "text/" <> _ = mime -> mime <> "; charset=utf-8"
      "application/json" = mime -> mime <> "; charset=utf-8"
      mime -> mime
    end
  end

  defp remove_preceding_slashes("/" <> rest), do: remove_preceding_slashes(rest)
  defp remove_preceding_slashes(path), do: path

  # `filepath.join`: the right side's leading slashes are dropped, and one
  # trailing slash of the result is removed.
  defp join(directory, "/"), do: drop_trailing_slash(directory)

  defp join(directory, relative) do
    drop_trailing_slash(
      drop_trailing_slash(directory) <> "/" <> remove_preceding_slashes(relative)
    )
  end

  defp drop_trailing_slash(path) do
    if String.ends_with?(path, "/"), do: binary_part(path, 0, byte_size(path) - 1), else: path
  end

  # `%XX` escapes must be two hex digits; a `%` without two following bytes
  # is kept literally; the result must be valid UTF-8.
  defp percent_decode(input), do: percent_decode(input, <<>>)

  defp percent_decode(<<?%, c0, c1, rest::binary>>, acc) do
    if hex?(c0) and hex?(c1),
      do: percent_decode(rest, <<acc::binary, String.to_integer(<<c0, c1>>, 16)>>),
      else: :error
  end

  defp percent_decode(<<c, rest::binary>>, acc), do: percent_decode(rest, <<acc::binary, c>>)
  defp percent_decode(<<>>, acc), do: if(String.valid?(acc), do: {:ok, acc}, else: :error)

  defp hex?(c), do: c in ?0..?9 or c in ?a..?f or c in ?A..?F
end
