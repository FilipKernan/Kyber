# Reporter sandbox: plots, trajectory overlays and HTML/SVG reports. Archivist uses it too (zstd, ripgrep).
#   docker build -t kyber/reporter-sandbox:latest bots/sandbox/images/reporter
# Ubuntu 26.04 LTS, the same base as the bench image.
FROM ubuntu:26.04
RUN apt-get update && apt-get install -y --no-install-recommends \
      python3 python3-venv git jq ca-certificates zstd ripgrep \
    && rm -rf /var/lib/apt/lists/*
# Python packages in a venv (Ubuntu's system Python refuses pip installs).
RUN python3 -m venv /opt/venv && /opt/venv/bin/pip install --no-cache-dir numpy pandas matplotlib evo
ENV PATH=/opt/venv/bin:$PATH MPLBACKEND=Agg
# The repos are mounted read-only at /repos; git needs to trust them to read history.
RUN git config --system --add safe.directory '*'
WORKDIR /workspace
