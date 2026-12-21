defmodule InternetOfDogs.DB.OAuth do
  @moduledoc """
  Storage of Sign in with Google and Apple (migration
  `009_oauth_identities`):

  - `oauth_transactions`: the single-use state of each sign-in in progress
    (`create_transaction/1`, `consume_transaction/2`);
  - `owner_identities`: which provider subject signs in to which owner,
    and the account resolution of a verified id_token
    (`resolve_or_create_owner/1`), which also starts the owner's session.

  Every query is parameterised SQL. Accounts are matched by the provider's
  immutable subject first; an email only ever links a provider to an
  existing account when the provider asserts it is verified, so an
  unverified address can never take over (or pre-register) an account.
  """

  alias InternetOfDogs.DB
  alias InternetOfDogs.DB.Owners
  alias InternetOfDogs.Domain.Owner

  @type provider :: :google | :apple

  @typedoc "A sign-in in progress, as `GET /api/v1/auth/oauth/:provider/start` stores it."
  @type new_transaction :: %{
          state_hash: String.t(),
          provider: provider(),
          nonce: String.t(),
          code_verifier: String.t(),
          return_to: String.t(),
          ttl_seconds: pos_integer()
        }

  @typedoc "What a callback needs back from its transaction."
  @type transaction :: %{nonce: String.t(), code_verifier: String.t(), return_to: String.t()}

  @typedoc """
  A verified sign-in: the provider, its subject (`sub`), the normalised
  email and whether the provider verified it, the display name for a new
  account, the `ADMIN_EMAILS` set and the digest of the new session token.
  """
  @type sign_in :: %{
          provider: provider(),
          subject: String.t(),
          email: String.t() | nil,
          email_verified: boolean(),
          display_name: String.t(),
          admin_emails: MapSet.t(String.t()),
          session_token_hash: String.t()
        }

  @typedoc """
  The owner signed in to, and whether the sign-in created the account
  (`created`) or linked the provider to an existing account by its
  verified email (`linked`).
  """
  @type resolution :: %{owner: Owner.t(), created: boolean(), linked: boolean()}

  @typedoc """
  Why a sign-in was refused: the id_token carried no usable email
  (`:missing_email`), the email is not verified by the provider
  (`:unverified_email`), the owner with this email already has another
  identity of the same provider (`:provider_conflict`), PostgreSQL rejected
  the email (`:invalid_email`), or an account with the email appeared
  concurrently (`:account_conflict`).
  """
  @type resolve_error ::
          :missing_email
          | :unverified_email
          | :provider_conflict
          | :invalid_email
          | :account_conflict
          | DB.error()

  @typedoc "A linked identity of an owner (never the session or other secrets)."
  @type identity :: %{
          provider: provider(),
          subject: String.t(),
          email: String.t() | nil,
          email_verified: boolean(),
          created_at: InternetOfDogs.Domain.Time.t()
        }

  @doc """
  Store a new sign-in, after deleting the expired ones (so abandoned
  sign-ins never pile up). Expiry uses the database clock, like
  `consume_transaction/2`.
  """
  @spec create_transaction(new_transaction()) :: :ok | {:error, DB.error()}
  def create_transaction(tx) do
    insert = """
    INSERT INTO oauth_transactions (state_hash, provider, nonce, code_verifier, return_to, expires_at)
         VALUES ($1, $2, $3, $4, $5, NOW() + make_interval(secs => $6))\
    """

    params = [
      tx.state_hash,
      Atom.to_string(tx.provider),
      tx.nonce,
      tx.code_verifier,
      tx.return_to,
      tx.ttl_seconds
    ]

    with {:ok, _} <- DB.query("DELETE FROM oauth_transactions WHERE expires_at <= NOW()", []),
         {:ok, _} <- DB.query(insert, params) do
      :ok
    end
  end

  @doc """
  Take (delete and return) the unexpired transaction of `provider` with
  this state digest. A state works once: a replayed or unknown state, an
  expired one, or one started for the other provider is `:invalid_state`.
  """
  @spec consume_transaction(provider(), String.t()) ::
          {:ok, transaction()} | {:error, :invalid_state | DB.error()}
  def consume_transaction(provider, state_hash) do
    sql = """
    DELETE FROM oauth_transactions
         WHERE state_hash = $1 AND provider = $2 AND expires_at > NOW()
         RETURNING nonce, code_verifier, return_to\
    """

    case DB.one(DB.query(sql, [state_hash, Atom.to_string(provider)]), :invalid_state) do
      {:ok, [nonce, code_verifier, return_to]} ->
        {:ok, %{nonce: nonce, code_verifier: code_verifier, return_to: return_to}}

      {:error, _} = error ->
        error
    end
  end

  @doc """
  Resolve a verified sign-in to an owner and start a session for it, in one
  transaction:

  1. a known `(provider, subject)` signs in to its owner (the identity's
     stored email is refreshed);
  2. otherwise the id_token must carry an email (`:missing_email`) that the
     provider verified (`:unverified_email`): the owner with that email
     gets this identity linked (`linked: true`; `:provider_conflict` if
     it already has another identity of the provider), or, when there is
     none, a new owner is created without a password (`created: true`),
     as a platform admin if the email is in `ADMIN_EMAILS`.
  """
  @spec resolve_or_create_owner(sign_in()) :: {:ok, resolution()} | {:error, resolve_error()}
  def resolve_or_create_owner(sign_in) do
    DB.transaction(fn ->
      with {:ok, resolution} <- resolve(sign_in),
           :ok <- Owners.start_session(resolution.owner.id, sign_in.session_token_hash) do
        {:ok, resolution}
      end
    end)
  end

  defp resolve(sign_in) do
    case find_by_identity(sign_in.provider, sign_in.subject) do
      {:ok, {owner, identity_id}} ->
        with :ok <- refresh_identity(identity_id, sign_in) do
          {:ok, %{owner: owner, created: false, linked: false}}
        end

      {:error, :not_found} ->
        resolve_by_email(sign_in)

      {:error, _} = error ->
        error
    end
  end

  defp resolve_by_email(%{email: nil}), do: {:error, :missing_email}
  defp resolve_by_email(%{email_verified: false}), do: {:error, :unverified_email}

  defp resolve_by_email(sign_in) do
    case find_owner_by_email(sign_in.email) do
      {:ok, owner} ->
        with :ok <- link_identity(owner, sign_in) do
          {:ok, %{owner: owner, created: false, linked: true}}
        end

      {:error, :not_found} ->
        with {:ok, owner} <- create_owner(sign_in),
             :ok <- link_identity(owner, sign_in) do
          {:ok, %{owner: owner, created: true, linked: false}}
        end

      {:error, _} = error ->
        error
    end
  end

  # The owner of an identity, locking the identity row.
  defp find_by_identity(provider, subject) do
    sql =
      "SELECT " <>
        Owners.qualified_columns("o") <>
        ", i.id::text FROM owner_identities i JOIN owners o ON o.id = i.owner_id " <>
        "WHERE i.provider = $1 AND i.provider_subject = $2 FOR UPDATE OF i"

    with {:ok, row} <- DB.one(DB.query(sql, [Atom.to_string(provider), subject]), :not_found) do
      {owner_columns, [identity_id]} = Enum.split(row, length(row) - 1)
      {:ok, {Owners.decode_row(owner_columns), identity_id}}
    end
  end

  # What the provider asserts now, for support; never changes owners.email.
  defp refresh_identity(identity_id, sign_in) do
    sql = """
    UPDATE owner_identities
         SET email = COALESCE($2, email), email_verified = $3
         WHERE id = $1\
    """

    params = [DB.uuid_param(identity_id), sign_in.email, sign_in.email_verified]
    with {:ok, _} <- DB.query(sql, params), do: :ok
  end

  # The owner with this email, locked so a concurrent link waits.
  defp find_owner_by_email(email) do
    sql =
      "SELECT " <> Owners.qualified_columns("o") <> " FROM owners o WHERE o.email = $1 FOR UPDATE"

    with {:ok, row} <- DB.one(DB.query(sql, [email]), :not_found),
         do: {:ok, Owners.decode_row(row)}
  end

  defp link_identity(owner, sign_in) do
    sql = """
    INSERT INTO owner_identities (owner_id, provider, provider_subject, email, email_verified)
         VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT DO NOTHING
         RETURNING owner_id::text\
    """

    params = [
      DB.uuid_param(owner.id),
      Atom.to_string(sign_in.provider),
      sign_in.subject,
      sign_in.email,
      sign_in.email_verified
    ]

    case DB.query(sql, params) do
      {:ok, %{rows: [_]}} -> :ok
      # Either the owner already has an identity of this provider, or this
      # subject was linked concurrently: only the latter, to this same
      # owner, is fine.
      {:ok, %{rows: []}} -> linked_concurrently(owner, sign_in)
      {:error, _} = error -> error
    end
  end

  defp linked_concurrently(owner, sign_in) do
    case find_by_identity(sign_in.provider, sign_in.subject) do
      {:ok, {%{id: id}, _identity_id}} when id == owner.id -> :ok
      {:ok, _other_owner} -> {:error, :account_conflict}
      {:error, :not_found} -> {:error, :provider_conflict}
      {:error, _} = error -> error
    end
  end

  # A new passwordless owner; an admin only when ADMIN_EMAILS lists the email.
  defp create_owner(sign_in) do
    role = if MapSet.member?(sign_in.admin_emails, sign_in.email), do: "admin", else: "owner"

    sql =
      "INSERT INTO owners (email, display_name, password_hash, role) " <>
        "VALUES ($1, $2, NULL, $3) ON CONFLICT (email) DO NOTHING RETURNING " <>
        Owners.qualified_columns("owners")

    case DB.query(sql, [sign_in.email, sign_in.display_name, role]) do
      {:ok, %{rows: [row]}} ->
        {:ok, Owners.decode_row(row)}

      {:ok, %{rows: []}} ->
        {:error, :account_conflict}

      {:error, {:query_failed, %Postgrex.Error{postgres: %{code: :check_violation}}}} ->
        {:error, :invalid_email}

      {:error, _} = error ->
        error
    end
  end

  @doc "The identities linked to an owner, oldest first."
  @spec list_identities_for_owner(String.t()) :: {:ok, [identity()]} | {:error, DB.error()}
  def list_identities_for_owner(owner_id) do
    sql = """
    SELECT provider, provider_subject, email, email_verified, created_at
         FROM owner_identities
         WHERE owner_id = $1
         ORDER BY created_at ASC, provider ASC\
    """

    DB.all(DB.query(sql, [DB.uuid_param(owner_id)]), fn
      [provider, subject, email, email_verified, created_at] ->
        %{
          provider: String.to_existing_atom(provider),
          subject: subject,
          email: email,
          email_verified: email_verified,
          created_at: DB.timestamp(created_at)
        }
    end)
  end
end
