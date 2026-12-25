FROM rust:1.100-alpine AS build
RUN apk add --no-cache musl-dev gcc g++ make cmake linux-headers
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src src
COPY www www
RUN cargo build --release --locked && cp target/release/fleet-assistant-chat /app

# The Matrix server: the project's own static program, checked against its known checksum.
FROM alpine:3.22 AS tuwunel
RUN apk add --no-cache ca-certificates curl zstd
RUN set -e; \
  case "$(uname -m)" in \
    x86_64) f=x86_64-v1 s=0e8ae951cd07d2badca4a09d5cd93149b6058aafdec3ae34cbb612ca31bd0ce5 ;; \
    aarch64) f=aarch64-v8 s=d792519e091d49cc9307e2c639b6076f27be6dec7eca9e46a7adbf64398ee3ba ;; \
    *) exit 1 ;; \
  esac; \
  curl -fsSL -o /t.zst "https://github.com/matrix-construct/tuwunel/releases/download/v2.1.1/v2.1.1-release-default-$f-linux-gnu-tuwunel.zst"; \
  echo "$s  /t.zst" | sha256sum -c; \
  zstd -dq /t.zst -o /tuwunel; chmod 755 /tuwunel

# Two static programs and the list of certificate authorities. No shell or tools for an intruder.
FROM scratch
COPY --from=tuwunel /etc/ssl/certs/ca-certificates.crt /ca.crt
COPY --from=tuwunel /tuwunel /tuwunel
COPY --from=build /app /fleet-assistant-chat
ENV SSL_CERT_FILE=/ca.crt
CMD ["/fleet-assistant-chat"]
