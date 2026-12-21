defmodule InternetOfDogsWeb.ErrorJSON do
  @moduledoc """
  Renders exceptions that escape a handler (configured as the endpoint's
  `render_errors`). Like the original Gleam backend's crash handling, an
  unexpected crash is a `500` with `{"error": "Internal server error"}`,
  never an HTML page or a stack trace.
  """

  @messages %{
    "400" => "Bad request",
    "404" => "Not found",
    "405" => "Method not allowed",
    "413" => "Request body is too large",
    "415" => "Unsupported media type",
    "500" => "Internal server error"
  }

  def render(template, _assigns) do
    status = template |> String.split(".") |> hd()
    %{"error" => Map.get(@messages, status, "Request failed")}
  end
end
