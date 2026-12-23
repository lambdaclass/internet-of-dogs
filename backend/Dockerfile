# syntax=docker/dockerfile:1

# Build context: the repository root, so the `test` stage can read the shared
# protocol vectors in protocol/vectors/. Build with
#   docker build -f backend/Dockerfile .                 (runtime image)
#   docker build -f backend/Dockerfile --target test .   (format, build, tests)
# backend/Dockerfile.dockerignore allowlists the files the build needs, so
# firmware/, .git/ and build outputs never reach the Docker daemon.

# Build stage -----------------------------------------------------------------
# Elixir 1.20.5 on Erlang/OTP 28.5.0.10 and Alpine 3.25.1. The runtime stage
# uses the same Alpine release, so the release's ERTS links against the same
# musl, OpenSSL and ncurses.
FROM hexpm/elixir:1.20.5-erlang-28.5.0.10-alpine-3.25.1 AS builder

ENV LANG=C.UTF-8 \
    MIX_ENV=prod

# The project sits at /repo/backend so that `../protocol/vectors` resolves
# like it does in a checkout.
WORKDIR /repo/backend

RUN mix local.hex --force \
 && mix local.rebar --force

# Dependencies first, so source edits do not invalidate the deps layers.
COPY backend/mix.exs backend/mix.lock backend/.formatter.exs ./
COPY backend/config ./config
RUN mix deps.get --check-locked \
 && mix deps.compile

COPY backend/lib ./lib
# priv/migrations holds the SQL migrations applied at startup and priv/static
# the live map. Both must be present before `mix release` so they are bundled
# into the release, where Application.app_dir(:internet_of_dogs, "priv") finds them.
COPY backend/priv ./priv
RUN mix compile --warnings-as-errors \
 && mix release

# Test stage (opt-in): docker build -f backend/Dockerfile --target test .
# The protocol vectors are only needed here, so the runtime image does not
# depend on them. Unit tests need no database (config/test.exs).
# Besides formatting, warnings and the tests, it refuses a lock entry that
# no dependency needs and a dependency cycle between source files.
FROM builder AS test
ENV MIX_ENV=test
RUN mix deps.compile
COPY backend/test ./test
COPY protocol/vectors /repo/protocol/vectors
RUN mix format --check-formatted \
 && mix deps.unlock --check-unused \
 && mix compile --warnings-as-errors \
 && mix xref graph --format cycles --fail-above 0 \
 && mix test --warnings-as-errors

# Runtime stage (default) ------------------------------------------------------
FROM alpine:3.25.1 AS runtime

RUN apk add --no-cache libstdc++ libgcc ncurses-libs openssl ca-certificates \
 && addgroup -S app && adduser -S -G app -H -h /app app

COPY --from=builder --chown=app:app /repo/backend/_build/prod/rel/internet_of_dogs /app

USER app
WORKDIR /app

# A single node: no Erlang distribution (and no epmd) in the container.
# SIGTERM (docker stop) shuts the VM down cleanly.
ENV LANG=C.UTF-8 \
    RELEASE_DISTRIBUTION=none \
    PORT=8080
EXPOSE 8080

ENTRYPOINT ["/app/bin/internet_of_dogs"]
CMD ["start"]
