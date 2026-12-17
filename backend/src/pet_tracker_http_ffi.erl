%% Outgoing HTTP requests through OTP's built-in `httpc` (inets) and `ssl`.
%% No third-party HTTP client or NIF is involved.
%%
%% Used by the alert delivery worker to POST webhooks and Web Push messages.
%% Redirects are never followed (`{autoredirect, false}`): a receiver must
%% not be able to bounce a signed request to another host, such as an
%% internal address the URL validation would have refused. HTTPS peers are
%% verified against the operating system's CA store
%% (`public_key:cacerts_get/0`), with hostname checking; if no CA store is
%% available HTTPS requests fail rather than going out unverified.
-module(pet_tracker_http_ffi).

-export([post/5]).

%% The httpc profile used for deliveries, separate from the default one so
%% its connection pool and options belong to this application alone.
-define(PROFILE, pet_tracker_delivery).

%% POST `Body` to `Url`. Header names and values, the URL and the content
%% type are binaries. Returns `{ok, {Status, Headers, Body}}` with lowercase
%% header names, or `{error, Reason}` with a readable reason.
post(Url, Headers, ContentType, Body, TimeoutMs) ->
    try
        ok = ensure_started(),
        UrlString = binary_to_list(Url),
        Request = {
            UrlString,
            [{binary_to_list(Name), binary_to_list(Value)} || {Name, Value} <- Headers],
            binary_to_list(ContentType),
            Body
        },
        HttpOptions = [
            {timeout, TimeoutMs},
            {connect_timeout, min(TimeoutMs, 5000)},
            {autoredirect, false}
            | ssl_options(Url)
        ],
        Options = [{body_format, binary}, {full_result, true}],
        case httpc:request(post, Request, HttpOptions, Options, ?PROFILE) of
            {ok, {{_Version, Status, _Reason}, ResponseHeaders, ResponseBody}} ->
                {ok, {Status, [normalise_header(Header) || Header <- ResponseHeaders], ResponseBody}};
            {error, Reason} ->
                {error, describe(Reason)}
        end
    catch
        throw:{no_ca_store, Detail} ->
            {error, <<"no CA certificate store available: ", Detail/binary>>};
        Class:Error ->
            {error, describe({Class, Error})}
    end.

ensure_started() ->
    {ok, _} = application:ensure_all_started(inets),
    {ok, _} = application:ensure_all_started(ssl),
    case inets:start(httpc, [{profile, ?PROFILE}]) of
        {ok, _} -> configure();
        {error, {already_started, _}} -> ok
    end.

%% Receivers never get to set cookies on later deliveries.
configure() ->
    httpc:set_options([{cookies, disabled}], ?PROFILE).

%% HTTPS: verify the peer certificate chain and host name.
%% `ssl_verify_host_options` (OTP 25+) reads the system CA store and matches
%% wildcard host names. Plain HTTP (allowed only when insecure delivery URLs
%% are enabled) needs no TLS options.
ssl_options(Url) ->
    case string:lowercase(binary:part(Url, 0, min(8, byte_size(Url)))) of
        <<"https://">> ->
            try
                [{ssl, httpc:ssl_verify_host_options(true)}]
            catch
                _:Error -> throw({no_ca_store, describe(Error)})
            end;
        _ ->
            []
    end.

normalise_header({Name, Value}) ->
    {string:lowercase(unicode:characters_to_binary(Name)), unicode:characters_to_binary(Value)}.

describe(Reason) ->
    unicode:characters_to_binary(io_lib:format("~0p", [Reason])).
