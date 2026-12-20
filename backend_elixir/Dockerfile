# syntax=docker/dockerfile:1

# Build context: the repository root, so the build can copy the SQL migrations
# and the live map from backend/priv/ (their single source of truth) and the
# `test` stage can read the shared protocol vectors in protocol/vectors/.
# Build with
#   docker build -f backend_elixir/Dockerfile .                 (runtime image)
#   docker build -f backend_elixir/Dockerfile --target test .   (format, build, tests)
# backend_elixir/Dockerfile.dockerignore allowlists the files the build needs,
# so firmware/, .git/, the Gleam sources and build outputs never reach the
# Docker daemon.

# Build stage -----------------------------------------------------------------
# Elixir 1.20.5 on Erlang/OTP 28.5.0.10 and Alpine 3.25.1. The runtime stage
# uses the same Alpine release, so the release's ERTS links against the same
# musl, OpenSSL and ncurses.
FROM hexpm/elixir:1.20.5-erlang-28.5.0.10-alpine-3.25.1 AS builder

ENV LANG=C.UTF-8 \
    MIX_ENV=prod

# The project sits at /repo/backend_elixir so that `../protocol/vectors`
# resolves like it does in a checkout.
WORKDIR /repo/backend_elixir

RUN mix local.hex --force \
 && mix local.rebar --force

# Dependencies first, so source edits do not invalidate the deps layers.
COPY backend_elixir/mix.exs backend_elixir/mix.lock backend_elixir/.formatter.exs ./
COPY backend_elixir/config ./config
RUN mix deps.get --check-locked \
 && mix deps.compile

COPY backend_elixir/lib ./lib
# priv/migrations holds the SQL migrations applied at startup and priv/static
# the live map. Both are copied from the Gleam backend, which owns them, and
# must be present before `mix release` so they are bundled into the release,
# where Application.app_dir(:pet_tracker, "priv") finds them.
COPY backend/priv/migrations ./priv/migrations
COPY backend/priv/static ./priv/static
RUN mix compile --warnings-as-errors \
 && mix release

# Test stage (opt-in): docker build -f backend_elixir/Dockerfile --target test .
# The protocol vectors are only needed here, so the runtime image does not
# depend on them. Unit tests need no database (config/test.exs).
FROM builder AS test
ENV MIX_ENV=test
RUN mix deps.compile
COPY backend_elixir/test ./test
COPY protocol/vectors /repo/protocol/vectors
RUN mix format --check-formatted \
 && mix compile --warnings-as-errors \
 && mix test --warnings-as-errors

# Runtime stage (default) ------------------------------------------------------
FROM alpine:3.25.1 AS runtime

RUN apk add --no-cache libstdc++ libgcc ncurses-libs openssl ca-certificates \
 && addgroup -S app && adduser -S -G app -H -h /app app

COPY --from=builder --chown=app:app /repo/backend_elixir/_build/prod/rel/pet_tracker /app

USER app
WORKDIR /app

# A single node: no Erlang distribution (and no epmd) in the container.
# SIGTERM (docker stop) shuts the VM down cleanly.
ENV LANG=C.UTF-8 \
    RELEASE_DISTRIBUTION=none \
    PORT=8080
EXPOSE 8080

ENTRYPOINT ["/app/bin/pet_tracker"]
CMD ["start"]
