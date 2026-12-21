defmodule InternetOfDogs.AdminBootstrap do
  @moduledoc """
  Promotes the existing accounts listed in `ADMIN_EMAILS` to platform admins
  while the supervision tree starts, right after `InternetOfDogs.DB.Migrator`
  (so `owners.role` exists) and before the HTTP endpoint (so no request is
  served with a stale role). Accounts created later with a listed email
  (by a first Google or Apple sign-in, `InternetOfDogs.DB.OAuth`, or a
  development session, `InternetOfDogsWeb.AuthController.dev_session/2`) are
  created as admins instead.

  Like the migrator, `start_link/1` does its work and returns `:ignore`. It
  never demotes anyone: admins promoted through the API stay admins across
  restarts, and removing an email from `ADMIN_EMAILS` only stops future
  promotions. A failed promotion is logged and does not stop the API:
  without it the accounts simply stay owners, which is the safe side.
  """

  require Logger

  alias InternetOfDogs.DB.Owners

  @spec child_spec(keyword()) :: Supervisor.child_spec()
  def child_spec(opts) do
    %{id: __MODULE__, start: {__MODULE__, :start_link, [opts]}, restart: :temporary}
  end

  @spec start_link(keyword()) :: :ignore
  def start_link(opts) do
    opts |> Keyword.fetch!(:emails) |> promote()
    :ignore
  end

  @doc "Promote the accounts with these emails, logging how many changed."
  @spec promote([String.t()]) :: {:ok, non_neg_integer()} | {:error, term()}
  def promote(emails) do
    case Owners.promote_emails(emails) do
      {:ok, 0} = result ->
        result

      {:ok, count} = result ->
        Logger.info("Promoted #{count} admin account(s) from ADMIN_EMAILS")
        result

      {:error, error} = result ->
        Logger.error("Could not promote the ADMIN_EMAILS accounts: " <> inspect(error))
        result
    end
  end
end
