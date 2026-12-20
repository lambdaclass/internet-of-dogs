defmodule PetTrackerWeb.Endpoint do
  @moduledoc """
  The HTTP entry point (Bandit via `Bandit.PhoenixAdapter`).

  There is deliberately no `Plug.Parsers` here: like the original Gleam
  backend, a body is only read by the handlers that take one, after routing,
  so the method (`405`) and route (`404`) checks always come first and the
  `Content-Type` check (`415`) is the exact one wisp applies
  (`PetTrackerWeb.JsonBody`). Crashes are rendered as
  `{"error": "Internal server error"}` by `PetTrackerWeb.ErrorJSON`.
  """

  use Phoenix.Endpoint, otp_app: :pet_tracker

  plug PetTrackerWeb.Plugs.RequestLog
  # HEAD is answered as GET; Bandit omits the body.
  plug Plug.Head
  plug PetTrackerWeb.Plugs.NormalizePath
  plug PetTrackerWeb.Router
end
