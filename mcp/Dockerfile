# kyber-papers: the papers MCP server. Build context is mcp/.
FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock rustfmt.toml ./
COPY src ./src
RUN cargo build --release --locked --bin kyber-papers

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
 && useradd -u 10001 -m papers && mkdir -p /data && chown papers /data
COPY --from=build /src/target/release/kyber-papers /usr/local/bin/kyber-papers
USER papers
ENV KYBER_PAPERS_STORE=local KYBER_PAPERS_DIR=/data
EXPOSE 8940
CMD ["kyber-papers", "--http", "--host", "0.0.0.0", "--port", "8940"]
