FROM python:3.12-slim
WORKDIR /app
COPY requirements.txt .
RUN pip install --no-cache-dir -r requirements.txt
COPY store.py papers_mcp.py ./
RUN useradd -u 10001 -m papers && mkdir -p /data && chown papers /data
USER papers
ENV KYBER_PAPERS_STORE=local KYBER_PAPERS_DIR=/data
EXPOSE 8940
CMD ["python3", "papers_mcp.py", "--http", "--host", "0.0.0.0", "--port", "8940"]
