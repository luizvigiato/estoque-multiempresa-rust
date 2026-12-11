FROM rust:1.99 AS builder
WORKDIR /w
COPY . .
RUN cargo build --release --locked -p api -p cli

FROM debian:trixie-slim
RUN useradd --system --uid 10001 estoque
COPY --from=builder /w/target/release/api /w/target/release/estoque-cli /usr/local/bin/
USER estoque
EXPOSE 8080
CMD ["api"]
