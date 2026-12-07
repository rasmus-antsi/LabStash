# Labstash: one binary; the database is Postgres (DATABASE_URL).
# Build: docker build -t labstash .
# Run:   docker run -p 8080:8080 -e DATABASE_URL=postgres://... -e BOOTSTRAP_TOKEN=... labstash

# ---- build ----
FROM rust:1.99-slim-trixie AS build
WORKDIR /app

# Build the dependencies first, with empty sources, so this slow layer is cached
# and only reruns when Cargo.toml or Cargo.lock change.
COPY Cargo.toml Cargo.lock build.rs ./
RUN mkdir src migrations \
    && echo 'fn main() {}' > src/main.rs \
    && touch src/lib.rs \
    && cargo build --release --locked \
    && rm -rf src migrations

# Now the real code. Migrations are compiled into the binary by sqlx::migrate!().
# touch: COPY keeps old timestamps, which could make cargo skip the rebuild.
COPY migrations ./migrations
COPY src ./src
RUN touch src/main.rs src/lib.rs && cargo build --release --locked

# ---- run ----
# No TLS or database client libraries are linked, so a bare Debian image is enough.
FROM debian:trixie-slim
COPY --from=build /app/target/release/labstash /usr/local/bin/labstash

RUN useradd --system --uid 10001 labstash
USER labstash
ENV PORT=8080
EXPOSE 8080
CMD ["labstash"]
