defmodule InternetOfDogsWeb.Endpoint do
  @moduledoc """
  The HTTP entry point (Bandit via `Bandit.PhoenixAdapter`).

  There is deliberately no `Plug.Parsers` here: like the original Gleam
  backend, a body is only read by the handlers that take one, after routing,
  so the method (`405`) and route (`404`) checks always come first and the
  `Content-Type` check (`415`) is the exact one wisp applies
  (`InternetOfDogsWeb.JsonBody`). Crashes are rendered as
  `{"error": "Internal server error"}` by `InternetOfDogsWeb.ErrorJSON`.
  """

  use Phoenix.Endpoint, otp_app: :internet_of_dogs

  plug InternetOfDogsWeb.Plugs.RequestLog
  # HEAD is answered as GET; Bandit omits the body.
  plug Plug.Head
  plug InternetOfDogsWeb.Plugs.NormalizePath
  plug InternetOfDogsWeb.Router
end
