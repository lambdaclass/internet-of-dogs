defmodule InternetOfDogsWeb.Endpoint do
  @moduledoc """
  The HTTP entry point (Bandit via `Bandit.PhoenixAdapter`).

  There is deliberately no `Plug.Parsers` here: a body is only read by the
  handlers that take one, after routing, so the method (`405`) and route
  (`404`) checks always come first and the `Content-Type` check (`415`) is
  the one in `InternetOfDogsWeb.JsonBody`. Only a CORS preflight is answered
  before routing (`InternetOfDogsWeb.Plugs.Cors`). Crashes are rendered as
  `{"error": "Internal server error"}` by `InternetOfDogsWeb.ErrorJSON`.
  """

  use Phoenix.Endpoint, otp_app: :internet_of_dogs

  plug InternetOfDogsWeb.Plugs.RequestLog
  # HEAD is answered as GET; Bandit omits the body.
  plug Plug.Head
  plug InternetOfDogsWeb.Plugs.NormalizePath
  plug InternetOfDogsWeb.Plugs.Cors
  plug InternetOfDogsWeb.Router
end
