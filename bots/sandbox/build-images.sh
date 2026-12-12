#!/usr/bin/env bash
# Build the custom sandbox images (Bench, Reporter). The other bots use Hermes' own image.
set -euo pipefail
cd "$(dirname "$0")/images"
docker build -t kyber/bench-sandbox:jazzy bench
docker build -t kyber/reporter-sandbox:latest reporter
