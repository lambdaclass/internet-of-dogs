# Hermetic TLC runner for the V5 TLA+ model of the collar-backend protocol.
#
#   docker build -t internet-of-dogs-formal formal
#   docker run --rm internet-of-dogs-formal
#
# The image pins the JRE (Eclipse Temurin 21, multi-arch amd64/arm64) and the
# tla2tools.jar of the TLA+ v1.7.4 GitHub release, an immutable asset whose
# SHA-256 is verified at build time. The entrypoint is scripts/check.sh: the
# main model, every deliberately broken variant in broken/, and every known
# firmware gap in gaps/.
FROM eclipse-temurin:21-jre-alpine

ARG TLA2TOOLS_VERSION=1.7.4
ARG TLA2TOOLS_SHA256=936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88

RUN apk add --no-cache bash \
    && mkdir -p /opt/tla \
    && wget -q -O /opt/tla/tla2tools.jar \
        "https://github.com/tlaplus/tlaplus/releases/download/v${TLA2TOOLS_VERSION}/tla2tools.jar" \
    && echo "${TLA2TOOLS_SHA256}  /opt/tla/tla2tools.jar" | sha256sum -c -

ENV TLA2TOOLS_JAR=/opt/tla/tla2tools.jar

WORKDIR /formal
COPY . /formal

# Arguments are passed to the script, e.g. --summary-file /out/summary.md.
ENTRYPOINT ["/formal/scripts/check.sh"]
