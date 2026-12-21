defmodule InternetOfDogs.DB.Migrations do
  @moduledoc """
  Versioned SQL migrations from `priv/migrations/`, applied automatically at
  startup. Ported from the original Gleam backend with identical semantics
  (table, lock key, ordering, checksums and log lines), so databases it
  migrated start up unchanged.

  Migrations are plain SQL files named `NNN_description.sql`: a unique
  three-digit number, an underscore and a description made of lowercase ASCII
  letters, digits and underscores. They run in file name order, and each one
  runs at most once per database.

  `run/2` applies every pending migration inside a single transaction that
  first takes a transaction-scoped advisory lock (`pg_advisory_xact_lock`):

  - concurrent API instances serialise instead of racing;
  - PostgreSQL releases the lock on commit or rollback, so it never leaks into
    a pooled connection;
  - if any statement fails, nothing is applied or recorded.

  Applied migrations are recorded in `schema_migrations` with the SHA-256
  checksum of their file. If an applied file changes later, `run/2` fails with
  a checksum mismatch instead of silently ignoring the edit.

  Each file is split into statements (`split_statements/1`) that run one at a
  time with the extended query protocol, so a failure names its statement.
  """

  alias InternetOfDogs.Domain.Validation

  # Key of the advisory lock that serialises migration runs. Its bytes spell
  # `pet_migr` in ASCII, the key the original Gleam backend used.
  @lock_key 0x7065745F6D696772

  @transaction_control ["ABORT", "BEGIN", "COMMIT", "END", "ROLLBACK", "START"]

  defmodule Migration do
    @moduledoc "One migration file, parsed."
    @enforce_keys [:version, :number, :checksum, :statements]
    defstruct @enforce_keys

    @typedoc """
    `version` is the file name without `.sql` (the `schema_migrations` key),
    `number` its three-digit prefix, `checksum` the lowercase hex SHA-256 of
    the file and `statements` its statements in order.
    """
    @type t :: %__MODULE__{
            version: String.t(),
            number: String.t(),
            checksum: String.t(),
            statements: [String.t()]
          }
  end

  @type summary :: %{applied: [String.t()], already_applied: non_neg_integer()}

  @type error ::
          {:directory_unreadable, path :: String.t(), reason :: String.t()}
          | {:no_migrations, path :: String.t()}
          | {:invalid_file_name, file_name :: String.t()}
          | {:file_unreadable, path :: String.t(), reason :: String.t()}
          | {:duplicate_number, number :: String.t(), first :: String.t(), second :: String.t()}
          | {:empty_migration, version :: String.t()}
          | {:transaction_control, version :: String.t(), statement :: String.t()}
          | {:checksum_mismatch, version :: String.t(), expected :: String.t(),
             actual :: String.t()}
          | {:number_already_applied, version :: String.t(), applied_version :: String.t()}
          | {:statement_failed, version :: String.t(), index :: pos_integer(),
             statement :: String.t(), error :: Exception.t()}
          | {:database_error, Exception.t()}

  @doc "The bundled `priv/migrations` directory."
  @spec default_directory() :: String.t()
  def default_directory, do: Application.app_dir(:internet_of_dogs, "priv/migrations")

  # Running ------------------------------------------------------------------

  @doc """
  Load the migrations in `directory` and apply the pending ones with `repo`.

  Raises `DBConnection.ConnectionError` when no database connection is
  available, so the caller can retry; every other failure is returned.
  """
  @spec run(module(), String.t()) :: {:ok, summary()} | {:error, error()}
  def run(repo, directory) do
    with {:ok, migrations} <- load(directory) do
      apply_all(repo, migrations)
    end
  end

  defp apply_all(repo, migrations) do
    repo.transaction(
      fn ->
        with :ok <- lock(repo),
             :ok <- create_tracking_table(repo),
             {:ok, applied} <- applied_checksums(repo),
             {:ok, to_apply} <- pending(migrations, applied),
             :ok <- apply_each(repo, to_apply) do
          %{
            applied: Enum.map(to_apply, & &1.version),
            already_applied: length(migrations) - length(to_apply)
          }
        else
          {:error, error} -> repo.rollback(error)
        end
      end,
      timeout: :infinity
    )
  end

  # Waits for the migration lock; PostgreSQL releases it when the transaction
  # ends. pg_advisory_xact_lock returns `void`, so it is called in FROM, as in
  # the original Gleam backend.
  defp lock(repo) do
    with {:ok, _} <- query(repo, "SELECT 1 FROM pg_advisory_xact_lock($1)", [@lock_key]),
         do: :ok
  end

  defp create_tracking_table(repo) do
    sql = """
    CREATE TABLE IF NOT EXISTS schema_migrations (
           version    TEXT PRIMARY KEY,
           checksum   TEXT NOT NULL,
           applied_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
         )\
    """

    with {:ok, _} <- query(repo, sql, []), do: :ok
  end

  defp applied_checksums(repo) do
    with {:ok, %{rows: rows}} <-
           query(repo, "SELECT version, checksum FROM schema_migrations", []) do
      {:ok, Map.new(rows, fn [version, checksum] -> {version, checksum} end)}
    end
  end

  defp apply_each(repo, migrations) do
    Enum.reduce_while(migrations, :ok, fn migration, :ok ->
      case apply_migration(repo, migration) do
        :ok -> {:cont, :ok}
        {:error, _} = error -> {:halt, error}
      end
    end)
  end

  defp apply_migration(repo, migration) do
    migration.statements
    |> Enum.with_index(1)
    |> Enum.reduce_while(:ok, fn {statement, index}, :ok ->
      case Ecto.Adapters.SQL.query(repo, statement, [], timeout: :infinity) do
        {:ok, _} ->
          {:cont, :ok}

        {:error, error} ->
          {:halt, {:error, {:statement_failed, migration.version, index, statement, error}}}
      end
    end)
    |> case do
      :ok ->
        with {:ok, _} <-
               query(
                 repo,
                 "INSERT INTO schema_migrations (version, checksum) VALUES ($1, $2)",
                 [migration.version, migration.checksum]
               ),
             do: :ok

      error ->
        error
    end
  end

  defp query(repo, sql, params) do
    case Ecto.Adapters.SQL.query(repo, sql, params, timeout: :infinity) do
      {:ok, result} -> {:ok, result}
      {:error, error} -> {:error, {:database_error, error}}
    end
  end

  # Planning -----------------------------------------------------------------

  @doc """
  The migrations that still have to run, in order, given the `version =>
  checksum` pairs already recorded in `schema_migrations`.

  Fails with a checksum mismatch if an applied migration's file changed, and
  with `:number_already_applied` if a pending migration reuses the number of a
  different applied one (a renamed file would otherwise run a second time).
  Recorded versions with no matching file are ignored, so an older build can
  still start against a database migrated by a newer one.
  """
  @spec pending([Migration.t()], %{String.t() => String.t()}) ::
          {:ok, [Migration.t()]} | {:error, error()}
  def pending(migrations, applied) do
    applied_numbers =
      Map.new(applied, fn {version, _} -> {String.slice(version, 0, 3), version} end)

    migrations
    |> Enum.reduce_while({:ok, []}, fn migration, {:ok, acc} ->
      case Map.fetch(applied, migration.version) do
        {:ok, checksum} when checksum == migration.checksum ->
          {:cont, {:ok, acc}}

        {:ok, checksum} ->
          {:halt, {:error, {:checksum_mismatch, migration.version, checksum, migration.checksum}}}

        :error ->
          case Map.fetch(applied_numbers, migration.number) do
            {:ok, applied_version} ->
              {:halt, {:error, {:number_already_applied, migration.version, applied_version}}}

            :error ->
              {:cont, {:ok, [migration | acc]}}
          end
      end
    end)
    |> case do
      {:ok, acc} -> {:ok, Enum.reverse(acc)}
      error -> error
    end
  end

  # Loading ------------------------------------------------------------------

  @doc "Read and validate the `.sql` files in `directory`, ordered by file name."
  @spec load(String.t()) :: {:ok, [Migration.t()]} | {:error, error()}
  def load(directory) do
    with {:ok, entries} <- list_directory(directory),
         {:ok, files} <-
           read_files(directory, Enum.filter(entries, &String.ends_with?(&1, ".sql"))) do
      case files do
        [] -> {:error, {:no_migrations, directory}}
        _ -> from_files(files)
      end
    end
  end

  defp list_directory(directory) do
    case File.ls(directory) do
      {:ok, entries} -> {:ok, entries}
      {:error, reason} -> {:error, {:directory_unreadable, directory, describe_posix(reason)}}
    end
  end

  defp read_files(directory, file_names) do
    Enum.reduce_while(file_names, {:ok, []}, fn file_name, {:ok, acc} ->
      path = directory <> "/" <> file_name

      case File.read(path) do
        {:ok, contents} ->
          if String.valid?(contents),
            do: {:cont, {:ok, [{file_name, contents} | acc]}},
            else: {:halt, {:error, {:file_unreadable, path, "Not UTF-8"}}}

        {:error, reason} ->
          {:halt, {:error, {:file_unreadable, path, describe_posix(reason)}}}
      end
    end)
  end

  defp describe_posix(reason), do: reason |> :file.format_error() |> List.to_string()

  @doc """
  Validate migrations given as `{file_name, contents}` pairs and order them by
  file name (byte order, which equals numeric order for three-digit prefixes).
  """
  @spec from_files([{String.t(), String.t()}]) :: {:ok, [Migration.t()]} | {:error, error()}
  def from_files(files) do
    files
    |> Enum.sort_by(fn {file_name, _} -> file_name end)
    |> Enum.reduce_while({:ok, []}, fn {file_name, contents}, {:ok, acc} ->
      case parse(file_name, contents) do
        {:ok, migration} -> {:cont, {:ok, [migration | acc]}}
        error -> {:halt, error}
      end
    end)
    |> case do
      {:ok, acc} ->
        migrations = Enum.reverse(acc)
        with :ok <- check_unique_numbers(migrations), do: {:ok, migrations}

      error ->
        error
    end
  end

  defp parse(file_name, contents) do
    with {:ok, {number, version}} <- parse_file_name(file_name) do
      statements = split_statements(contents)

      cond do
        statements == [] ->
          {:error, {:empty_migration, version}}

        statement = Enum.find(statements, &transaction_control?/1) ->
          {:error, {:transaction_control, version, statement}}

        true ->
          {:ok,
           %Migration{
             version: version,
             number: number,
             checksum: checksum(contents),
             statements: statements
           }}
      end
    end
  end

  @doc """
  Split `NNN_description.sql` into its number and its version (the file name
  without `.sql`): `001_initial_schema.sql` gives
  `{"001", "001_initial_schema"}`.
  """
  @spec parse_file_name(String.t()) :: {:ok, {String.t(), String.t()}} | {:error, error()}
  def parse_file_name(file_name) do
    with true <- String.ends_with?(file_name, ".sql"),
         version = binary_part(file_name, 0, byte_size(file_name) - 4),
         <<number::binary-size(3), "_", description::binary>> <- version,
         true <- all_bytes?(number, &digit?/1),
         true <- description != "",
         true <- all_bytes?(description, &description_byte?/1) do
      {:ok, {number, version}}
    else
      _ -> {:error, {:invalid_file_name, file_name}}
    end
  end

  # Migrations are sorted by file name, so files sharing a number are adjacent.
  defp check_unique_numbers([first, second | _]) when first.number == second.number,
    do: {:error, {:duplicate_number, first.number, first.version, second.version}}

  defp check_unique_numbers([_ | rest]), do: check_unique_numbers(rest)
  defp check_unique_numbers([]), do: :ok

  @doc "Lowercase hexadecimal SHA-256 digest of a migration file's contents."
  @spec checksum(binary()) :: String.t()
  def checksum(contents), do: :sha256 |> :crypto.hash(contents) |> Base.encode16(case: :lower)

  # Whether a statement starts or ends a transaction (`BEGIN`, `COMMIT`, ...).
  defp transaction_control?(statement) do
    keyword = statement |> leading_letters(0) |> then(&binary_part(statement, 0, &1))
    String.upcase(keyword) in @transaction_control
  end

  defp leading_letters(<<byte, rest::binary>>, count) do
    if letter?(byte), do: leading_letters(rest, count + 1), else: count
  end

  defp leading_letters(_, count), do: count

  # Statement splitting ------------------------------------------------------

  @doc """
  Split a SQL script into its statements on top-level semicolons.

  Semicolons inside these constructs do not split: string constants (`'...'`
  with `''` escapes, and `E'...'`, which also allows backslash escapes),
  quoted identifiers (`"..."` with `""` escapes), dollar-quoted strings
  (`$$...$$`, `$tag$...$tag$`), `-- ...` comments and nested `/* ... */`
  comments.

  Each statement spans from its first token to its last one, so surrounding
  whitespace and comments are dropped (comments inside a statement are kept)
  and empty or comment-only chunks disappear. An unterminated quote or
  comment runs to the end of the script and is kept, so PostgreSQL reports
  the syntax error instead of the SQL being silently discarded.
  """
  @spec split_statements(String.t()) :: [String.t()]
  def split_statements(sql), do: scan(sql, 0, %{sql: sql, span: nil, statements: []})

  # The splitter works on bytes. Every delimiter is ASCII, and bytes of
  # multi-byte UTF-8 characters are never ASCII, so statement boundaries
  # always fall between characters.

  defp scan(<<";", after_::binary>>, position, splitter),
    do: scan(after_, position + 1, end_statement(splitter))

  defp scan(<<"--", after_::binary>>, position, splitter) do
    {after_, end_} = skip_line(after_, position + 2)
    scan(after_, end_, splitter)
  end

  defp scan(<<"/*", after_::binary>>, position, splitter) do
    case skip_block_comment(after_, position + 2, 1) do
      {:ok, after_, end_} -> scan(after_, end_, splitter)
      {:unterminated, end_} -> scan(<<>>, end_, add_token(splitter, position, end_))
    end
  end

  defp scan(<<e, "'", after_::binary>>, position, splitter) when e in [?E, ?e],
    do: token(splitter, position, skip_quoted(after_, position + 2, ?', true))

  defp scan(<<"'", after_::binary>>, position, splitter),
    do: token(splitter, position, skip_quoted(after_, position + 1, ?', false))

  defp scan(<<"\"", after_::binary>>, position, splitter),
    do: token(splitter, position, skip_quoted(after_, position + 1, ?", false))

  defp scan(<<"$", after_::binary>> = rest, position, splitter) do
    case dollar_tag_length(after_, 0) do
      {:ok, tag_length} ->
        delimiter_length = tag_length + 2
        <<delimiter::binary-size(^delimiter_length), body::binary>> = rest

        token(
          splitter,
          position,
          skip_dollar_quoted(body, position + delimiter_length, delimiter)
        )

      # A `$` that does not open a dollar quote, e.g. a parameter (`$1`).
      :error ->
        token(splitter, position, {after_, position + 1})
    end
  end

  defp scan(<<byte, after_::binary>>, position, splitter) do
    cond do
      space?(byte) ->
        scan(after_, position + 1, splitter)

      # Keywords, identifiers and numbers are consumed whole, so a `$` inside
      # an identifier such as `price$usd` never opens a dollar quote, and `E'`
      # is only recognised at the start of a token.
      word_byte?(byte) ->
        token(splitter, position, skip_word(after_, position + 1))

      true ->
        token(splitter, position, {after_, position + 1})
    end
  end

  defp scan(<<>>, _position, splitter), do: Enum.reverse(end_statement(splitter).statements)

  defp token(splitter, start, {rest, end_}),
    do: scan(rest, end_, add_token(splitter, start, end_))

  defp add_token(%{span: nil} = splitter, start, end_), do: %{splitter | span: {start, end_}}

  defp add_token(%{span: {first, _}} = splitter, _start, end_),
    do: %{splitter | span: {first, end_}}

  defp end_statement(%{span: nil} = splitter), do: splitter

  defp end_statement(%{span: {start, end_}} = splitter) do
    statement = binary_part(splitter.sql, start, end_ - start)
    %{splitter | span: nil, statements: [statement | splitter.statements]}
  end

  # Skip a `--` comment, including its trailing newline.
  defp skip_line(<<"\n", after_::binary>>, position), do: {after_, position + 1}
  defp skip_line(<<_, after_::binary>>, position), do: skip_line(after_, position + 1)
  defp skip_line(<<>>, position), do: {<<>>, position}

  # Skip the rest of a `/* ... */` comment, which may contain nested ones.
  defp skip_block_comment(<<"*/", after_::binary>>, position, 1), do: {:ok, after_, position + 2}

  defp skip_block_comment(<<"*/", after_::binary>>, position, depth),
    do: skip_block_comment(after_, position + 2, depth - 1)

  defp skip_block_comment(<<"/*", after_::binary>>, position, depth),
    do: skip_block_comment(after_, position + 2, depth + 1)

  defp skip_block_comment(<<_, after_::binary>>, position, depth),
    do: skip_block_comment(after_, position + 1, depth)

  defp skip_block_comment(<<>>, position, _depth), do: {:unterminated, position}

  # Skip the rest of a quoted string or identifier closed by `quote`. A
  # doubled quote is an escaped quote and, when `backslashes` is set, a
  # backslash escapes the next byte.
  defp skip_quoted(<<quote, quote, after_::binary>>, position, quote, backslashes),
    do: skip_quoted(after_, position + 2, quote, backslashes)

  defp skip_quoted(<<quote, after_::binary>>, position, quote, _backslashes),
    do: {after_, position + 1}

  defp skip_quoted(<<?\\, _, after_::binary>>, position, quote, true),
    do: skip_quoted(after_, position + 2, quote, true)

  defp skip_quoted(<<_, after_::binary>>, position, quote, backslashes),
    do: skip_quoted(after_, position + 1, quote, backslashes)

  defp skip_quoted(<<>>, position, _quote, _backslashes), do: {<<>>, position}

  # Length of the tag of a dollar quote whose opening `$` was just consumed:
  # `$$` has an empty tag and `$body$` has tag `body`. Tags follow identifier
  # rules but cannot contain `$` or start with a digit.
  defp dollar_tag_length(<<"$", _::binary>>, length), do: {:ok, length}

  defp dollar_tag_length(<<byte, after_::binary>>, length) do
    if tag_start_byte?(byte) or (length > 0 and digit?(byte)),
      do: dollar_tag_length(after_, length + 1),
      else: :error
  end

  defp dollar_tag_length(<<>>, _length), do: :error

  # Skip the body of a dollar-quoted string up to and including its closing
  # delimiter.
  defp skip_dollar_quoted(rest, position, delimiter) do
    size = byte_size(delimiter)

    case rest do
      <<^delimiter::binary-size(^size), after_::binary>> ->
        {after_, position + size}

      <<_, after_::binary>> ->
        skip_dollar_quoted(after_, position + 1, delimiter)

      <<>> ->
        {<<>>, position}
    end
  end

  defp skip_word(<<byte, after_::binary>> = rest, position) do
    if word_byte?(byte), do: skip_word(after_, position + 1), else: {rest, position}
  end

  defp skip_word(<<>>, position), do: {<<>>, position}

  defp all_bytes?(bytes, predicate), do: bytes |> :binary.bin_to_list() |> Enum.all?(predicate)

  # Space, \t, \n, \v, \f and \r.
  defp space?(byte), do: byte == 0x20 or (byte >= 0x09 and byte <= 0x0D)
  defp digit?(byte), do: byte >= ?0 and byte <= ?9
  defp letter?(byte), do: (byte >= ?A and byte <= ?Z) or (byte >= ?a and byte <= ?z)

  # Bytes that may start a dollar-quote tag: letters, `_`, and any non-ASCII
  # byte (PostgreSQL allows non-ASCII letters in identifiers).
  defp tag_start_byte?(byte), do: letter?(byte) or byte == ?_ or byte >= 0x80

  # Bytes of keywords, identifiers and numbers.
  defp word_byte?(byte), do: tag_start_byte?(byte) or digit?(byte) or byte == ?$

  defp description_byte?(byte), do: (byte >= ?a and byte <= ?z) or digit?(byte) or byte == ?_

  # Errors -------------------------------------------------------------------

  @doc "A one-line, human-readable description of a migration error."
  @spec describe_error(error()) :: String.t()
  def describe_error({:directory_unreadable, path, reason}),
    do: "cannot read the migrations directory #{path}: #{reason}"

  def describe_error({:no_migrations, path}), do: "no .sql migration files found in #{path}"

  def describe_error({:invalid_file_name, file_name}) do
    "invalid migration file name #{file_name}: expected NNN_description.sql (three digits, an " <>
      "underscore, then lowercase letters, digits or underscores)"
  end

  def describe_error({:file_unreadable, path, reason}),
    do: "cannot read migration file #{path}: #{reason}"

  def describe_error({:duplicate_number, number, first, second}),
    do: "migrations #{first} and #{second} share number #{number}"

  def describe_error({:empty_migration, version}),
    do: "migration #{version} contains no SQL statements"

  def describe_error({:transaction_control, version, statement}) do
    "migration #{version} must not control the transaction (#{preview(statement)}); " <>
      "every run is already wrapped in one transaction"
  end

  def describe_error({:checksum_mismatch, version, expected, actual}) do
    "migration #{version} was modified after it was applied (recorded checksum #{expected}, " <>
      "file checksum #{actual}); restore the file and add a new migration instead"
  end

  def describe_error({:number_already_applied, version, applied_version}) do
    "migration #{version} reuses the number of applied migration #{applied_version}; " <>
      "applied migrations must not be renamed"
  end

  def describe_error({:statement_failed, version, index, statement, error}) do
    "migration #{version} failed at statement #{index} (#{preview(statement)}): " <>
      "#{describe_query_error(error)}; the run was rolled back and no migration was applied"
  end

  def describe_error({:database_error, error}), do: describe_query_error(error)

  defp describe_query_error(%Postgrex.Error{postgres: %{code: code} = postgres}) do
    "PostgreSQL error #{postgres.pg_code} (#{code}): #{postgres.message}"
  end

  defp describe_query_error(%{__exception__: true} = error), do: Exception.message(error)
  defp describe_query_error(other), do: inspect(other)

  # A statement on one line, truncated to 80 characters.
  defp preview(statement) do
    line = statement |> String.split("\n") |> Enum.map_join(" ", &Validation.trim/1)

    if String.length(line) > 80, do: String.slice(line, 0, 77) <> "...", else: line
  end
end
