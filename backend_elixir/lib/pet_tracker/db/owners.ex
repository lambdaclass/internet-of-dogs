defmodule PetTracker.DB.Owners do
  @moduledoc """
  Owner accounts and their sessions. SQL identical to
  `backend/src/pet_tracker/db/owners.gleam`.

  Sessions are stored by the SHA-256 digest of their token
  (`owner_sessions.token_hash`), never by the token itself.
  """

  alias PetTracker.DB
  alias PetTracker.Domain.{Owner, SessionToken}

  # The columns `decode/1` reads, in order. Never includes the password hash.
  @columns "id::text, email, display_name, created_at, community_handle"

  @typedoc """
  Why `register/3` did not create an account: the email is taken (`409`),
  PostgreSQL rejected the normalised email (`400`; the API's own validation
  catches every ASCII case, this covers Unicode emails whose lowercase form
  differs between Erlang and PostgreSQL), or another database failure.
  """
  @type register_error :: :email_taken | :email_rejected | {:register_failed, DB.error()}

  @doc "Create an owner and its first session in one transaction."
  @spec register(map(), String.t(), String.t()) ::
          {:ok, Owner.t()} | {:error, register_error()}
  def register(new, password_hash, token_hash) do
    result =
      DB.transaction(fn ->
        with {:ok, created} <- insert(new, password_hash),
             :ok <- wrap_register_error(insert_session(created.id, token_hash)) do
          {:ok, created}
        end
      end)

    case result do
      {:error, {:query_failed, _} = error} -> {:error, {:register_failed, error}}
      other -> other
    end
  end

  defp wrap_register_error(:ok), do: :ok
  defp wrap_register_error({:error, error}), do: {:error, {:register_failed, error}}

  defp insert(new, password_hash) do
    sql =
      "INSERT INTO owners (email, display_name, password_hash) " <>
        "VALUES ($1, $2, $3) ON CONFLICT (email) DO NOTHING RETURNING " <> @columns

    case DB.query(sql, [new.email, new.display_name, password_hash]) do
      {:error, {:query_failed, %Postgrex.Error{postgres: %{code: :check_violation} = pg}}} = error ->
        if String.ends_with?(to_string(pg[:constraint]), "owners_email_check"),
          do: {:error, :email_rejected},
          else: {:error, {:register_failed, elem(error, 1)}}

      result ->
        case DB.one(result, :conflict) do
          {:ok, row} -> {:ok, decode(row)}
          {:error, :conflict} -> {:error, :email_taken}
          {:error, error} -> {:error, {:register_failed, error}}
        end
    end
  end

  @doc "The owner with this (normalised) email and its password hash."
  @spec find_credentials(String.t()) :: {:ok, {Owner.t(), String.t()}} | {:error, DB.error()}
  def find_credentials(email) do
    sql = "SELECT " <> @columns <> ", password_hash FROM owners WHERE email = $1"

    with {:ok, row} <- DB.one(DB.query(sql, [email]), :not_found) do
      {owner_columns, [password_hash]} = Enum.split(row, 5)
      {:ok, {decode(owner_columns), password_hash}}
    end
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
    SELECT o.id::text, o.email, o.display_name, o.created_at, o.community_handle
         FROM owner_sessions s
         JOIN owners o ON o.id = s.owner_id
         WHERE s.token_hash = $1 AND s.expires_at > NOW()\
    """

    with {:ok, row} <- DB.one(DB.query(sql, [token_hash]), :not_found), do: {:ok, decode(row)}
  end

  @doc """
  Set (a string) or clear (`nil`) an owner's public community handle, which
  must already be validated by `PetTracker.Domain.Owner.validate_community_handle/1`.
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
    SELECT o.email, o.display_name, COUNT(d.id)::int
         FROM owners o
         LEFT JOIN devices d ON d.owner_id = o.id
         WHERE right(o.email, char_length($1)) = $1
         GROUP BY o.id, o.email, o.display_name
         ORDER BY o.display_name ASC, o.email ASC
         LIMIT 50\
    """

    DB.all(DB.query(sql, [Owner.demo_email_suffix()]), fn [email, display_name, pet_count] ->
      %{email: email, display_name: display_name, pet_count: pet_count}
    end)
  end

  defp decode([id, email, display_name, created_at, community_handle]) do
    %{
      id: id,
      email: email,
      display_name: display_name,
      created_at: DB.timestamp(created_at),
      community_handle: community_handle
    }
  end
end
