# Runtime image for the import bot. The binary is built beforehand (see README) and copied in, so the
# image never needs a Rust toolchain. The base needs glibc 2.39 or newer (the binary needs 2.39).
FROM ubuntu:24.04
RUN apt-get update \
 && apt-get install -y --no-install-recommends git curl openssl ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY smechos-import-bot /usr/local/bin/smechos-import-bot
COPY deploy/smechos-import-run /usr/local/bin/smechos-import-run
# The container runs as an unprivileged uid chosen at run time (--user). State lives in a mounted volume,
# the App key is mounted read-only; neither is part of the image.
ENV HOME=/var/lib/smechos-import \
    SMECHBOT_STATE=/var/lib/smechos-import/state \
    SMECHBOT_KEY=/run/secrets/app-key.pem
ENTRYPOINT ["/usr/local/bin/smechos-import-run"]
