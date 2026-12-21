defmodule InternetOfDogs.DB.Owners do
  @moduledoc """
  Owner accounts and their sessions. SQL identical to the original Gleam
  backend's.

  Sessions are stored by the SHA-256 digest of their token
  (`owner_sessions.token_hash`), never by the token itself.

  Accounts are created without a password, by a first Google or Apple
  sign-in (`InternetOfDogs.DB.OAuth`) or, in development only, by
  `dev_session/3`. `owners.password_hash` (nullable since migration 009) is
  never read: hashes of accounts registered before password sign-in was
  removed stay in the table, unused.

  `role` is `owner` unless the account is a platform admin: set when the
  account is created, from `ADMIN_EMAILS`, by `promote_emails/1` at startup,
  or by an admin (`InternetOfDogs.DB.Admin.set_owner_role/3`). Never by the
  caller.
  """

  alias InternetOfDogs.DB
  alias InternetOfDogs.Domain.{Owner, SessionToken}

  # The columns `decode/1` reads, in order. Never includes the password hash.
  @columns "id::text, email, display_name, created_at, community_handle, role"

  @typedoc """
  Why `dev_session/3` could not sign in: PostgreSQL rejected the normalised
  email (`:email_rejected`, a `400`; the API's own validation catches every
  ASCII case, this covers Unicode emails whose lowercase form differs
  between Erlang and PostgreSQL), or another database failure.
  """
  @type dev_session_error :: :email_rejected | DB.error()

  @doc """
  The `DEV_AUTH_ENABLED` development sign-in: find the owner with this
  (normalised) email or create it without a password, then start a session
  for it, all in one transaction.

  An existing account is used exactly as it is: its role, display name,
  community handle, devices and linked identities are never changed, and
  `display_name` and `role` are ignored. A new account gets `display_name`
  and `role` (`:admin` only when its email is in `ADMIN_EMAILS`, decided by
  the caller). Two concurrent first sign-ins with the same email create one
  account: the loser of the `ON CONFLICT (email) DO NOTHING` insert reads
  back the winner's row.
  """
  @spec dev_session(%{email: String.t(), display_name: String.t()}, String.t(), Owner.role()) ::
          {:ok, Owner.t()} | {:error, dev_session_error()}
  def dev_session(request, token_hash, role) do
    DB.transaction(fn ->
      with {:ok, owner} <- find_or_create_passwordless(request, role),
           :ok <- start_session(owner.id, token_hash) do
        {:ok, owner}
      end
    end)
  end

  defp find_or_create_passwordless(request, role) do
    case find_by_email(request.email) do
      {:error, :not_found} -> insert_passwordless(request, role)
      found -> found
    end
  end

  defp insert_passwordless(request, role) do
    sql =
      "INSERT INTO owners (email, display_name, password_hash, role) " <>
        "VALUES ($1, $2, NULL, $3) ON CONFLICT (email) DO NOTHING RETURNING " <> @columns

    params = [request.email, request.display_name, Owner.role_to_string(role)]

    case DB.query(sql, params) do
      {:ok, %{rows: [row]}} ->
        {:ok, decode(row)}

      # Created concurrently: the insert waited for the other transaction to
      # commit, so a new statement sees its row.
      {:ok, %{rows: []}} ->
        case find_by_email(request.email) do
          {:error, :not_found} -> {:error, :conflict}
          found -> found
        end

      {:error, {:query_failed, %Postgrex.Error{postgres: %{code: :check_violation} = pg}}} = error ->
        if String.ends_with?(to_string(pg[:constraint]), "owners_email_check"),
          do: {:error, :email_rejected},
          else: error

      {:error, _} = error ->
        error
    end
  end

  @doc """
  The owner with this (normalised) email, or `:not_found`. Never reads the
  password hash. Used by the `DEMO_MODE` demo login and by
  `dev_session/3`.
  """
  @spec find_by_email(String.t()) :: {:ok, Owner.t()} | {:error, DB.error()}
  def find_by_email(email) do
    sql = "SELECT " <> @columns <> " FROM owners WHERE email = $1"

    with {:ok, row} <- DB.one(DB.query(sql, [email]), :not_found), do: {:ok, decode(row)}
  end

  @doc """
  Store a new session for an owner, first dropping that owner's expired
  sessions so the table does not grow without bound.
  """
  @spec start_session(String.t(), String.t()) :: :ok | {:error, DB.error()}
  def start_session(owner_id, token_hash) do
    sql = "DELETE FROM owner_sessions WHERE owner_id = $1 AND expires_at <= NOW()"

    with {:ok, _} <- DB.query(sql, [DB.uuid_param(owner_id)]),
         do: insert_session(owner_id, token_hash)
  end

  defp insert_session(owner_id, token_hash) do
    sql =
      "INSERT INTO owner_sessions (token_hash, owner_id, expires_at) " <>
        "VALUES ($1, $2, NOW() + make_interval(secs => $3))"

    params = [token_hash, DB.uuid_param(owner_id), SessionToken.ttl_seconds()]
    with {:ok, _} <- DB.query(sql, params), do: :ok
  end

  @doc "The owner of an unexpired session, or `:not_found`."
  @spec find_by_session(String.t()) :: {:ok, Owner.t()} | {:error, DB.error()}
  def find_by_session(token_hash) do
    sql = """
    SELECT o.id::text, o.email, o.display_name, o.created_at, o.community_handle, o.role
         FROM owner_sessions s
         JOIN owners o ON o.id = s.owner_id
         WHERE s.token_hash = $1 AND s.expires_at > NOW()\
    """

    with {:ok, row} <- DB.one(DB.query(sql, [token_hash]), :not_found), do: {:ok, decode(row)}
  end

  @doc """
  Set (a string) or clear (`nil`) an owner's public community handle, which
  must already be validated by `InternetOfDogs.Domain.Owner.validate_community_handle/1`.
  """
  @spec update_community_handle(String.t(), String.t() | nil) ::
          {:ok, Owner.t()} | {:error, DB.error()}
  def update_community_handle(owner_id, handle) do
    sql = "UPDATE owners SET community_handle = $2 WHERE id = $1 RETURNING " <> @columns

    with {:ok, row} <- DB.one(DB.query(sql, [DB.uuid_param(owner_id), handle]), :not_found),
         do: {:ok, decode(row)}
  end

  @doc "Delete a session. Deleting a session that no longer exists succeeds."
  @spec delete_session(String.t()) :: :ok | {:error, DB.error()}
  def delete_session(token_hash) do
    with {:ok, _} <- DB.query("DELETE FROM owner_sessions WHERE token_hash = $1", [token_hash]),
         do: :ok
  end

  @doc """
  The seeded demo accounts (emails ending in `Owner.demo_email_suffix/0`)
  with how many devices each owns, ordered by display name. Never reads
  password hashes.
  """
  @spec list_demo_accounts() :: {:ok, [Owner.demo_account()]} | {:error, DB.error()}
  def list_demo_accounts do
    sql = """
    SELECT o.email, o.display_name, COUNT(d.id)::int, o.role
         FROM owners o
         LEFT JOIN devices d ON d.owner_id = o.id
         WHERE right(o.email, char_length($1)) = $1
         GROUP BY o.id, o.email, o.display_name, o.role
         ORDER BY o.display_name ASC, o.email ASC
         LIMIT 50\
    """

    DB.all(DB.query(sql, [Owner.demo_email_suffix()]), fn [email, display_name, pet_count, role] ->
      {:ok, role} = Owner.role_from_string(role)
      %{email: email, display_name: display_name, pet_count: pet_count, role: role}
    end)
  end

  @doc """
  Make the accounts with these (normalised) emails platform admins, at
  startup from `ADMIN_EMAILS`. Accounts that are already admins, and emails
  without an account, are left alone; admins missing from the list are never
  demoted. Returns how many accounts were promoted.
  """
  @spec promote_emails([String.t()]) :: {:ok, non_neg_integer()} | {:error, DB.error()}
  def promote_emails([]), do: {:ok, 0}

  def promote_emails(emails) do
    sql = "UPDATE owners SET role = 'admin' WHERE email = ANY($1::text[]) AND role <> 'admin'"
    with {:ok, %{num_rows: count}} <- DB.query(sql, [emails]), do: {:ok, count}
  end

  @doc """
  The owner columns `decode_row/1` reads back, qualified with a table alias
  (for queries that read owners elsewhere, such as the admin role change).
  """
  @spec qualified_columns(String.t()) :: String.t()
  def qualified_columns(alias) do
    ["id::text", "email", "display_name", "created_at", "community_handle", "role"]
    |> Enum.map_join(", ", &(alias <> "." <> &1))
  end

  @doc "Decode the owner columns of a row (see `qualified_columns/1`)."
  @spec decode_row(list()) :: Owner.t()
  def decode_row(row), do: decode(row)

  defp decode([id, email, display_name, created_at, community_handle, role]) do
    {:ok, role} = Owner.role_from_string(role)

    %{
      id: id,
      email: email,
      display_name: display_name,
      created_at: DB.timestamp(created_at),
      community_handle: community_handle,
      role: role
    }
  end
end
