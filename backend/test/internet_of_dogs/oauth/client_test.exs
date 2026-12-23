defmodule InternetOfDogs.OAuth.ClientTest do
  use ExUnit.Case, async: true

  import InternetOfDogs.OidcFixtures

  alias InternetOfDogs.Domain.P256
  alias InternetOfDogs.OAuth.{Client, Http, JwksCache, Pkce}

  @google %{
    client_id: "client-123.apps.googleusercontent.com",
    client_secret: "google-secret",
    authorize_url: "https://accounts.google.com/o/oauth2/v2/auth",
    token_url: "https://oauth2.googleapis.com/token",
    jwks_url: "https://www.googleapis.com/oauth2/v3/certs",
    issuer: "https://accounts.google.com"
  }

  @redirect "https://pets.example.com/api/v1/auth/oauth/google/callback"
  @apple_redirect "https://pets.example.com/api/v1/auth/oauth/apple/callback"

  setup_all do
    pem = p256_pem()

    apple = %{
      client_id: "com.example.internetofdogs.web",
      team_id: "ABCDE12345",
      key_id: "KEY1234567",
      private_key: pem.scalar,
      authorize_url: "https://appleid.apple.com/auth/authorize",
      token_url: "https://appleid.apple.com/auth/token",
      jwks_url: "https://appleid.apple.com/auth/keys",
      issuer: "https://appleid.apple.com"
    }

    %{apple: apple, apple_public: pem.public}
  end

  defp tx do
    %{state: "state-abc", nonce: "nonce-xyz", code_verifier: Pkce.generate_verifier()}
  end

  defp query(url) do
    %URI{query: query} = URI.parse(url)
    URI.query_decoder(query) |> Enum.to_list()
  end

  # Authorization URLs -------------------------------------------------------------

  test "Google's authorization URL" do
    tx = tx()
    url = Client.authorize_url(:google, @google, @redirect, tx)
    assert String.starts_with?(url, @google.authorize_url <> "?")

    assert query(url) == [
             {"response_type", "code"},
             {"client_id", @google.client_id},
             {"redirect_uri", @redirect},
             {"scope", "openid email profile"},
             {"state", "state-abc"},
             {"nonce", "nonce-xyz"},
             {"code_challenge", Pkce.challenge_s256(tx.code_verifier)},
             {"code_challenge_method", "S256"},
             {"prompt", "select_account"}
           ]

    # The verifier itself never leaves the server.
    refute url =~ tx.code_verifier
    # Spaces are percent-encoded (RFC 3986), not `+`.
    assert url =~ "scope=openid%20email%20profile"
  end

  test "Apple's authorization URL asks for a form_post", %{apple: apple} do
    tx = tx()
    url = Client.authorize_url(:apple, apple, @apple_redirect, tx)
    assert String.starts_with?(url, apple.authorize_url <> "?")

    assert query(url) == [
             {"response_type", "code"},
             {"response_mode", "form_post"},
             {"client_id", apple.client_id},
             {"redirect_uri", @apple_redirect},
             {"scope", "name email"},
             {"state", "state-abc"},
             {"nonce", "nonce-xyz"},
             {"code_challenge", Pkce.challenge_s256(tx.code_verifier)},
             {"code_challenge_method", "S256"}
           ]
  end

  test "an authorization URL that already has a query is extended" do
    config = %{@google | authorize_url: "http://idp.test/google/authorize?tenant=a"}
    url = Client.authorize_url(:google, config, @redirect, tx())

    assert String.starts_with?(
             url,
             "http://idp.test/google/authorize?tenant=a&response_type=code"
           )
  end

  test "providers, callback paths and issuers" do
    assert Client.provider_from_string("google") == {:ok, :google}
    assert Client.provider_from_string("apple") == {:ok, :apple}

    for other <- ["Google", "facebook", "", "google "],
        do: assert(Client.provider_from_string(other) == :error)

    assert Client.callback_path(:google) == "/api/v1/auth/oauth/google/callback"
    assert Client.callback_path(:apple) == "/api/v1/auth/oauth/apple/callback"

    assert Client.accepted_issuers(:google, @google) ==
             ["https://accounts.google.com", "accounts.google.com"]

    assert Client.accepted_issuers(:google, %{issuer: "http://idp.test/google"}) ==
             ["http://idp.test/google"]

    assert Client.accepted_issuers(:apple, %{issuer: "https://appleid.apple.com"}) ==
             ["https://appleid.apple.com"]
  end

  # Code exchange --------------------------------------------------------------------

  defp recording_post(response) do
    test = self()

    fn url, fields ->
      send(test, {:posted, url, fields})
      response
    end
  end

  test "Google codes are exchanged with the client secret and the PKCE verifier" do
    post = recording_post({:ok, %{status: 200, headers: [], body: ~s({"id_token":"a.b.c"})}})

    assert Client.exchange_code(:google, @google, @redirect, "code-1", "verifier-1", 0, post) ==
             {:ok, "a.b.c"}

    assert_received {:posted, "https://oauth2.googleapis.com/token", fields}

    assert fields == [
             {"grant_type", "authorization_code"},
             {"code", "code-1"},
             {"redirect_uri", @redirect},
             {"client_id", @google.client_id},
             {"client_secret", "google-secret"},
             {"code_verifier", "verifier-1"}
           ]
  end

  test "Apple codes are exchanged with a fresh ES256 client secret", ctx do
    post = recording_post({:ok, %{status: 200, headers: [], body: ~s({"id_token":"x.y.z"})}})
    now = 1_766_000_000

    assert Client.exchange_code(:apple, ctx.apple, @apple_redirect, "c", "v", now, post) ==
             {:ok, "x.y.z"}

    assert_received {:posted, "https://appleid.apple.com/auth/token", fields}
    fields = Map.new(fields)
    assert fields["client_id"] == "com.example.internetofdogs.web"
    assert fields["code_verifier"] == "v"

    [header, claims, signature] = String.split(fields["client_secret"], ".")

    assert P256.ecdsa_verify_raw(
             header <> "." <> claims,
             Base.url_decode64!(signature, padding: false),
             ctx.apple_public
           )

    assert %{"iss" => "ABCDE12345", "sub" => "com.example.internetofdogs.web", "iat" => ^now} =
             Jason.decode!(Base.url_decode64!(claims, padding: false))
  end

  test "token endpoint failures carry only the OAuth error code" do
    failure = fn status, body ->
      post = recording_post({:ok, %{status: status, headers: [], body: body}})
      Client.exchange_code(:google, @google, @redirect, "c", "v", 0, post)
    end

    assert failure.(400, ~s({"error":"invalid_grant","error_description":"Bad Request: code=c"})) ==
             {:error, {:http_status, 400, "invalid_grant"}}

    assert failure.(401, ~s({"error":"Some free text with code=c"})) ==
             {:error, {:http_status, 401, nil}}

    assert failure.(500, "<html>") == {:error, {:http_status, 500, nil}}
    assert failure.(302, "") == {:error, {:http_status, 302, nil}}
    assert failure.(200, ~s({"access_token":"t"})) == {:error, :missing_id_token}
    assert failure.(200, ~s({"id_token":""})) == {:error, :missing_id_token}
    assert failure.(200, "not json") == {:error, :missing_id_token}

    post = recording_post({:error, "econnrefused"})

    assert Client.exchange_code(:google, @google, @redirect, "c", "v", 0, post) ==
             {:error, {:transport, "econnrefused"}}
  end

  test "an Apple key that cannot sign fails before any request", ctx do
    post = recording_post({:ok, %{status: 200, headers: [], body: ~s({"id_token":"x"})}})
    apple = %{ctx.apple | private_key: <<0::256>>}

    assert Client.exchange_code(:apple, apple, @apple_redirect, "c", "v", 0, post) ==
             {:error, :client_secret}

    refute_received {:posted, _, _}
  end

  # Over real httpc ------------------------------------------------------------------

  # A raw HTTP/1.1 server on 127.0.0.1 answering one connection per
  # response; each request goes to the test process.
  defp serve(responses) do
    {:ok, listen} =
      :gen_tcp.listen(0, [:binary, active: false, packet: :raw, ip: {127, 0, 0, 1}])

    {:ok, port} = :inet.port(listen)
    test = self()

    spawn_link(fn ->
      for raw <- responses do
        {:ok, socket} = :gen_tcp.accept(listen, 5000)
        {:ok, request} = read_request(socket, "")
        send(test, {:request, request})
        :ok = :gen_tcp.send(socket, raw)
        :gen_tcp.close(socket)
      end

      :gen_tcp.close(listen)
    end)

    "http://127.0.0.1:#{port}"
  end

  defp read_request(socket, buffer) do
    case :binary.split(buffer, "\r\n\r\n") do
      [head, body] ->
        [request_line | lines] = String.split(head, "\r\n")

        headers =
          Map.new(lines, fn line ->
            [name, value] = String.split(line, ":", parts: 2)
            {String.downcase(name), String.trim(value)}
          end)

        length = String.to_integer(Map.get(headers, "content-length", "0"))
        read_body(socket, %{line: request_line, headers: headers}, body, length)

      [_] ->
        with {:ok, data} <- :gen_tcp.recv(socket, 0, 5000),
             do: read_request(socket, buffer <> data)
    end
  end

  defp read_body(_socket, request, body, length) when byte_size(body) >= length,
    do: {:ok, Map.put(request, :body, body)}

  defp read_body(socket, request, body, length) do
    with {:ok, data} <- :gen_tcp.recv(socket, 0, 5000),
         do: read_body(socket, request, body <> data, length)
  end

  defp response(status_line, headers, body) do
    header_lines =
      Enum.map_join(
        headers ++ [{"Content-Length", byte_size(body)}, {"Connection", "close"}],
        fn {name, value} -> "#{name}: #{value}\r\n" end
      )

    "HTTP/1.1 " <> status_line <> "\r\n" <> header_lines <> "\r\n" <> body
  end

  test "the token request goes out as a form POST through httpc" do
    base =
      serve([
        response("200 OK", [{"Content-Type", "application/json"}], ~s({"id_token":"j.w.t"}))
      ])

    config = %{@google | token_url: base <> "/token"}

    assert Client.exchange_code(:google, config, @redirect, "c/1+2", "v~", 0) == {:ok, "j.w.t"}
    assert_receive {:request, request}
    assert request.line == "POST /token HTTP/1.1"
    assert request.headers["content-type"] == "application/x-www-form-urlencoded"
    assert request.headers["accept"] == "application/json"

    assert URI.decode_query(request.body) == %{
             "grant_type" => "authorization_code",
             "code" => "c/1+2",
             "redirect_uri" => @redirect,
             "client_id" => @google.client_id,
             "client_secret" => "google-secret",
             "code_verifier" => "v~"
           }
  end

  test "redirects from a token endpoint are not followed" do
    base =
      serve([
        response("302 Found", [{"Location", "http://127.0.0.1:1/elsewhere"}], ""),
        response("200 OK", [], ~s({"id_token":"never"}))
      ])

    config = %{@google | token_url: base <> "/token"}

    assert Client.exchange_code(:google, config, @redirect, "c", "v", 0) ==
             {:error, {:http_status, 302, nil}}

    assert_receive {:request, _}
    refute_receive {:request, _}, 200
  end

  test "a 503 with Retry-After from a provider is returned, never resent" do
    base =
      serve([
        response("503 Service Unavailable", [{"Retry-After", "0"}], "busy"),
        response("200 OK", [], ~s({"keys":[]}))
      ])

    assert {:ok, response} = Http.get(base <> "/jwks", "application/json")
    assert response.status == 503
    assert Http.header(response, "retry-after") == "0"
    assert_receive {:request, %{line: "GET /jwks HTTP/1.1"}}
    refute_receive {:request, _}, 300
  end

  test "JWK Sets are fetched with their Cache-Control max-age" do
    keys = ~s({"keys":[{"kid":"a","kty":"RSA"},"junk"]})

    base =
      serve([
        response("200 OK", [{"Cache-Control", "public, max-age=21600"}], keys),
        response("200 OK", [], ~s({"no_keys":true})),
        response("503 Service Unavailable", [], "")
      ])

    assert JwksCache.fetch(base <> "/jwks") ==
             {:ok, %{keys: [%{"kid" => "a", "kty" => "RSA"}], max_age_s: 21_600}}

    assert_receive {:request,
                    %{line: "GET /jwks HTTP/1.1", headers: %{"accept" => "application/json"}}}

    assert JwksCache.fetch(base <> "/jwks") == {:error, :invalid_jwks}
    assert JwksCache.fetch(base <> "/jwks") == {:error, {:http_status, 503}}
  end

  test "unreachable endpoints are transport errors" do
    {:ok, listen} = :gen_tcp.listen(0, ip: {127, 0, 0, 1})
    {:ok, port} = :inet.port(listen)
    :gen_tcp.close(listen)

    assert {:error, message} = Http.get("http://127.0.0.1:#{port}/jwks", "application/json")
    assert is_binary(message)
    assert Http.profile() == :internet_of_dogs_oauth
  end

  # Display names ------------------------------------------------------------------

  test "Apple's first-login user JSON" do
    assert Client.parse_apple_user(
             ~s({"name":{"firstName":"Lucía","lastName":"Gómez"},"email":"x@y.z"})
           ) ==
             "Lucía Gómez"

    assert Client.parse_apple_user(~s({"name":{"firstName":"  Ana  "}})) == "Ana"
    assert Client.parse_apple_user(~s({"name":{"lastName":"Gómez"}})) == "Gómez"
    assert Client.parse_apple_user(~s({"name":{"firstName":" ","lastName":""}})) == nil
    assert Client.parse_apple_user(~s({"name":{"firstName":1,"lastName":["x"]}})) == nil
    assert Client.parse_apple_user(~s({"name":{"firstName":"A\\nB"}})) == "A B"

    for malformed <- [nil, "", "{", "[]", "null", ~s({"name":"Ana"}), ~s({"email":"x@y.z"}), 42] do
      assert Client.parse_apple_user(malformed) == nil, inspect(malformed)
    end
  end

  test "display names: the provider's name, else the email local part, else Pet Owner" do
    assert Client.derive_display_name("  Ana Pérez ", "ana@example.com") == "Ana Pérez"
    assert Client.derive_display_name(nil, "ana.perez@example.com") == "ana.perez"
    assert Client.derive_display_name("   ", "ana@example.com") == "ana"
    assert Client.derive_display_name(nil, nil) == "Pet Owner"
    assert Client.derive_display_name("", "not-an-email") == "Pet Owner"
    assert Client.derive_display_name(nil, "@example.com") == "Pet Owner"
  end

  test "Apple Private Relay addresses never become display names" do
    assert Client.derive_display_name(nil, "q8x7k2m9p4@privaterelay.appleid.com") == "Pet Owner"

    assert Client.derive_display_name("Lucía Gómez", "q8x7k2m9p4@privaterelay.appleid.com") ==
             "Lucía Gómez"
  end

  test "display names are cut to 60 characters and lose control characters" do
    long = String.duplicate("ñ", 70)
    assert Client.derive_display_name(long, nil) == String.duplicate("ñ", 60)
    # A cut that ends in whitespace is trimmed again.
    assert Client.derive_display_name(String.duplicate("a", 59) <> "  b", nil) ==
             String.duplicate("a", 59)

    assert Client.derive_display_name("Ana\u0000\u0007Pérez\u009F", nil) == "Ana  Pérez"
    assert Client.derive_display_name(<<0xFF, 0xFE>>, "ana@example.com") == "ana"
  end
end
