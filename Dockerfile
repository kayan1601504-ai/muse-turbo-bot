FROM debian:bookworm-slim

RUN useradd --create-home --uid 10001 bot
WORKDIR /app

COPY zaka-rust-bot /app/muse-turbo-bot
COPY run.sh /app/run.sh
RUN chmod 0755 /app/muse-turbo-bot /app/run.sh \
    && mkdir -p /data \
    && chown -R bot:bot /app /data

ENV DATA_DIR=/data
ENV RUST_LOG=info

VOLUME ["/data"]
USER bot

ENTRYPOINT ["/app/run.sh"]
