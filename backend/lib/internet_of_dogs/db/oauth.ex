defmodule InternetOfDogs.DB.OAuth do
  @moduledoc """
  Storage of Sign in with Google and Apple (migration
  `009_oauth_identities`):

  - `oauth_transactions`: the single-use state of each sign-in in progress
    (`create_transaction/1`, `consume_transaction/2`);
  - `owner_identities`: which provider subject signs in to which owner,
    and the account resolution of a verified id_token
    (`resolve_or_create_owner/1`), which also starts the owner's session
    or, for a mobile sign-in, issues its single-use code;
  - `oauth_mobile_codes` (migration `012_mobile_oauth_handoff`): the codes
    that hand a finished sign-in over to the mobile app, which trades one
    for a session (`exchange_mobile_code/3`).

  Both tables carry the app's PKCE challenge of a mobile sign-in
  (`mobile_code_challenge`, migration `018_mobile_oauth_pkce`; `NULL` when it
  sent none).

  Every query is parameterised SQL. Accounts are matched by the provider's
  immutable subject first; an email only ever links a provider to an
  existing account when the provider asserts it is verified, so an
  unverified address can never take over (or pre-register) an account.
  """

  alias InternetOfDogs.DB
  alias InternetOfDogs.DB.Owners
  alias InternetOfDogs.Domain.Owner
  alias InternetOfDogs.OAuth.Pkce

  @type provider :: :google | :apple

  @typedoc "A sign-in in progress, as `GET /api/v1/auth/oauth/:provider/start` stores it."
  @type new_transaction :: %{
          state_hash: String.t(),
          provider: provider(),
          nonce: String.t(),
          code_verifier: String.t(),
          return_to: String.t(),
          mobile_code_challenge: String.t() | nil,
          ttl_seconds: pos_integer()
        }

  @typedoc "What a callback needs back from its transaction."
  @type transaction :: %{
          nonce: String.t(),
          code_verifier: String.t(),
          return_to: String.t(),
          mobile_code_challenge: String.t() | nil
        }

  @typedoc """
  What a finished sign-in grants: a session (the digest of its new token),
  or, for the mobile app, a single-use code to exchange for a session.
  """
  @type grant :: {:session, String.t()} | {:mobile_code, new_mobile_code()}

  @typedoc """
  A verified sign-in: the provider, its subject (`sub`), the normalised
  email and whether the provider verified it, the display name for a new
  account, the `ADMIN_EMAILS` set and what the sign-in grants.
  """
  @type sign_in :: %{
          provider: provider(),
          subject: String.t(),
          email: String.t() | nil,
          email_verified: boolean(),
          display_name: String.t(),
          admin_emails: MapSet.t(String.t()),
          grant: grant()
        }

  @typedoc """
  A mobile sign-in code to store: its digest, the PKCE challenge its exchange
  must answer (if any) and its lifetime in seconds.
  """
  @type new_mobile_code :: %{
          code_hash: String.t(),
          code_challenge: String.t() | nil,
          ttl_seconds: pos_integer()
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
    INSERT INTO oauth_transactions
           (state_hash, provider, nonce, code_verifier, return_to, mobile_code_challenge, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, NOW() + make_interval(secs => $7))\
    """

    params = [
      tx.state_hash,
      Atom.to_string(tx.provider),
      tx.nonce,
      tx.code_verifier,
      tx.return_to,
      tx.mobile_code_challenge,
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
         RETURNING nonce, code_verifier, return_to, mobile_code_challenge\
    """

    case DB.one(DB.query(sql, [state_hash, Atom.to_string(provider)]), :invalid_state) do
      {:ok, [nonce, code_verifier, return_to, mobile_code_challenge]} ->
        {:ok,
         %{
           nonce: nonce,
           code_verifier: code_verifier,
           return_to: return_to,
           mobile_code_challenge: mobile_code_challenge
         }}

      {:error, _} = error ->
        error
    end
  end

  @doc """
  Resolve a verified sign-in to an owner and grant it what `sign_in.grant`
  says (start a session, or issue a mobile code), in one transaction:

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
           :ok <- grant(resolution.owner.id, sign_in.grant) do
        {:ok, resolution}
      end
    end)
  end

  defp grant(owner_id, {:session, token_hash}), do: Owners.start_session(owner_id, token_hash)

  defp grant(owner_id, {:mobile_code, code}), do: create_mobile_code(owner_id, code)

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

      # Only the email check: a display name or role that PostgreSQL rejects
      # is a bug here, not something wrong with the provider's email.
      {:error,
       {:query_failed,
        %Postgrex.Error{postgres: %{code: :check_violation, constraint: "owners_email_check"}}}} ->
        {:error, :invalid_email}

      {:error, _} = error ->
        error
    end
  end

  # Store a mobile sign-in code, after deleting the expired ones (so codes
  # that were never exchanged do not pile up). Expiry uses the database
  # clock, like `consume_mobile_code/1`.
  @spec create_mobile_code(String.t(), new_mobile_code()) :: :ok | {:error, DB.error()}
  defp create_mobile_code(owner_id, code) do
    insert = """
    INSERT INTO oauth_mobile_codes (code_hash, owner_id, mobile_code_challenge, expires_at)
         VALUES ($1, $2, $3, NOW() + make_interval(secs => $4))\
    """

    params = [code.code_hash, DB.uuid_param(owner_id), code.code_challenge, code.ttl_seconds]

    with {:ok, _} <- DB.query("DELETE FROM oauth_mobile_codes WHERE expires_at <= NOW()", []),
         {:ok, _} <- DB.query(insert, params) do
      :ok
    end
  end

  # Take (delete) the unexpired mobile code with this digest and return its
  # owner's id and PKCE challenge. A code works once: a replayed, unknown or
  # expired code is `:invalid_code`.
  @spec consume_mobile_code(String.t()) ::
          {:ok, {String.t(), String.t() | nil}} | {:error, :invalid_code | DB.error()}
  defp consume_mobile_code(code_hash) do
    sql = """
    DELETE FROM oauth_mobile_codes
         WHERE code_hash = $1 AND expires_at > NOW()
         RETURNING owner_id::text, mobile_code_challenge\
    """

    case DB.one(DB.query(sql, [code_hash]), :invalid_code) do
      {:ok, [owner_id, code_challenge]} -> {:ok, {owner_id, code_challenge}}
      {:error, _} = error -> error
    end
  end

  @doc """
  Trade a mobile code for a session, in one transaction: consume the code
  (`consume_mobile_code/1`), check that `code_verifier` answers its PKCE
  challenge (`:invalid_verifier`) and start a session with this token digest
  for its owner, whom it returns. When the session cannot be started, the
  code is kept (the transaction rolls back), so the app can try again. So it
  is after a wrong or missing verifier: an app that stole the code can
  neither use it nor spend it before the one that started the sign-in.
  """
  @spec exchange_mobile_code(String.t(), String.t() | nil, String.t()) ::
          {:ok, Owner.t()} | {:error, :invalid_code | :invalid_verifier | DB.error()}
  def exchange_mobile_code(code_hash, code_verifier, session_token_hash) do
    DB.transaction(fn ->
      with {:ok, {owner_id, code_challenge}} <- consume_mobile_code(code_hash),
           :ok <- check_verifier(code_verifier, code_challenge),
           {:ok, owner} <- find_owner(owner_id),
           :ok <- Owners.start_session(owner_id, session_token_hash) do
        {:ok, owner}
      end
    end)
  end

  defp check_verifier(code_verifier, code_challenge) do
    if Pkce.verify_code_verifier(code_verifier, code_challenge),
      do: :ok,
      else: {:error, :invalid_verifier}
  end

  # The owner of a consumed code; the code's foreign key cascades on delete,
  # so it exists unless it was deleted in between (then the code is invalid).
  defp find_owner(owner_id) do
    sql = "SELECT " <> Owners.qualified_columns("o") <> " FROM owners o WHERE o.id = $1"

    with {:ok, row} <- DB.one(DB.query(sql, [DB.uuid_param(owner_id)]), :invalid_code),
         do: {:ok, Owners.decode_row(row)}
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
