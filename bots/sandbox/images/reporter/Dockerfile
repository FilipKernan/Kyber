# Reporter sandbox: trajectory overlays, metric cards, before/after plots per commit.
#   docker build -t kyber/reporter-sandbox:latest bots/sandbox/images/reporter
FROM python:3.12-slim
RUN apt-get update && apt-get install -y --no-install-recommends git jq \
    && rm -rf /var/lib/apt/lists/*
RUN pip install --no-cache-dir numpy pandas matplotlib evo
# The repo is mounted read-only at /repos; git needs to trust it to read history.
RUN git config --system --add safe.directory '*'
ENV MPLBACKEND=Agg
WORKDIR /workspace
