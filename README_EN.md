# Japanese Legal MCP Server (`legal-mcp`)

[![Python](https://img.shields.io/badge/python-3.14+-blue.svg)](https://www.python.org/downloads/)
[![Node.js](https://img.shields.io/badge/node-20+-339933.svg)](https://nodejs.org/)
[![Rust](https://img.shields.io/badge/rust-2021-orange.svg)](https://www.rust-lang.org/)
[![License](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
[![GitHub](https://img.shields.io/badge/GitHub-repository-black.svg)](https://github.com/lijunjie2232/legal-mcp)

[![English](https://img.shields.io/badge/English-US-blue.svg)](README_EN.md)
[![日本語](https://img.shields.io/badge/日本語-JA-blue.svg)](README.md)

A Model Context Protocol (MCP) server for searching and exploring Japanese legal documents stored in Elasticsearch. It provides three implementations — **Python**, **Node.js / TypeScript (`js_legal`)**, and **Rust (`rust_legal`)** — supporting Kuromoji-powered Japanese law search, formatted full-document retrieval, raw JSON access, and cluster/index monitoring.

## Implementations Comparison

| Implementation | Directory | Transports | Tools | Config Resolution |
| :--- | :--- | :--- | :---: | :--- |
| **Python** | `legal_mcp/` | `stdio`, `sse`, `streamable-http` | 4 | `<repo_root>/config.yaml` |
| **Node.js / TypeScript** | `js_legal/` | `stdio` | 5 (includes `get_index_state`) | `<repo_root>/config.yaml` |
| **Rust** | `rust_legal/` | `stdio` | 5 (includes `get_index_state`) | `LEGAL_MCP_CONFIG` env → parent dirs of binary → `./config.yaml` |

## Key Features

- 🔍 **Japanese Law Search (`search_laws`)**: Multi-field Kuromoji search with exact/wildcard boosting on law titles, abbreviations, kana, and law numbers, phrase proximity boost, and era / law-type filtering (auto-normalizes English, Japanese, and `snake_case` values)
- 📄 **Full Document Retrieval (`get_law_by_id`)**: Retrieve formatted Markdown output with metadata and structured legal content sections (article titles, captions, sentences, enactment statements, appendix table titles)
- 💾 **Raw JSON Access (`get_raw_json_by_id`)**: Access the complete `raw_full_json` structure by law ID
- 📊 **Cluster & Index Monitoring (`get_cluster_status`, `get_index_state`)**: Inspect Elasticsearch health, node count, document count, store size, shards, and replicas
- 🎯 **Smart Highlighting**: Extracts matched headings and up to 3 relevant sentence fragments
- 🌐 **Multi-Runtime & Transport Support**: Python supports `stdio`, `sse`, and `streamable-http`; Node.js and Rust provide lightweight `stdio` servers

## Installation & Build

### 1. Node.js / TypeScript (`js_legal/`)

```bash
git clone https://github.com/lijunjie2232/legal-mcp.git
cd legal-mcp
cp config.example.yaml config.yaml

cd js_legal
npm install   # or pnpm install
npm run build # emits build/index.js
```

### 2. Rust (`rust_legal/`)

```bash
cd legal-mcp/rust_legal
cargo build --release
# Binary: target/release/legal-mcp
```

### 3. Python (`legal_mcp/`)

#### Quick Install Script
```bash
bash -c "$(curl -fsSL https://raw.githubusercontent.com/lijunjie2232/legal-mcp/refs/heads/master/install.sh)"
```

#### Using uv (Recommended)
```bash
git clone https://github.com/lijunjie2232/legal-mcp.git
cd legal-mcp
cp config.example.yaml config.yaml
uv sync
```

#### Using pip
```bash
python -m venv .venv
source .venv/bin/activate  # Windows: .venv\Scripts\activate
pip install -e .
```

## Configuration

Copy `config.example.yaml` to `config.yaml` in the project root:

```yaml
# Elasticsearch connection settings
es:
  host: "https://l2533584225-elasticsearch-legal-docs.hf.space"
  # port: 9200
  # scheme: "https"
  user: "llm_searcher"
  password: "llm_searcher"

# Index settings
index:
  name: "legal_documents"

# Log settings
log:
  level: "INFO"
  # file: "/path/to/logfile.log"  # Uncomment to enable file logging
```

- If `es.host` begins with `http://` or `https://`, it is used as a full URL; otherwise `scheme`, `host`, and `port` are combined (Node.js and Rust fall back to `http://localhost:9200` when omitted).
- **Rust (`rust_legal`)** also supports overriding the config file path via `LEGAL_MCP_CONFIG=/path/to/config.yaml`. Otherwise it walks up to 5 parent directories from the executable, then checks `./config.yaml`.

## Usage

### Node.js / TypeScript
```bash
cd js_legal
npm start
# or
node build/index.js
```

### Rust
```bash
cd rust_legal
./target/release/legal-mcp
# With explicit config path
LEGAL_MCP_CONFIG=/path/to/config.yaml ./target/release/legal-mcp
```

### Python (CLI)
```bash
# Default (stdio)
legal-mcp

# Specific transport
legal-mcp stdio              # Standard I/O (Claude Desktop, etc.)
legal-mcp sse                # Server-Sent Events
legal-mcp streamable-http    # Streamable HTTP

# Alternative entry points
python run_server.py stdio
python -m legal_mcp.mcp_runner stdio
```

### MCP Client Configuration Example (`mcpServers`)

```json
{
  "mcpServers": {
    "legal-mcp-node": {
      "command": "node",
      "args": ["/path/to/legal-mcp/js_legal/build/index.js"]
    },
    "legal-mcp-rust": {
      "command": "/path/to/legal-mcp/rust_legal/target/release/legal-mcp",
      "env": {
        "LEGAL_MCP_CONFIG": "/path/to/legal-mcp/config.yaml"
      }
    }
  }
}
```

### Python API

```python
import asyncio
from legal_mcp import search_laws, get_law_by_id, get_raw_json_by_id, get_cluster_status

async def main():
    # Always query in Japanese (Kuromoji index)
    results = await search_laws("日本国憲法", era="Showa", law_type="Constitution", limit=5)
    print(results)

    # Retrieve formatted law details
    law = await get_law_by_id("419AC1000000051_20260521_504AC0000000048")
    print(law)

    # Retrieve raw JSON
    raw_data = await get_raw_json_by_id("419AC1000000051_20260521_504AC0000000048")
    print(raw_data)

    # Check cluster health
    status = await get_cluster_status()
    print(status)

asyncio.run(main())
```

## Available MCP Tools

1. **`search_laws`**: Search Japanese laws and regulations
   - Parameters:
     - `query` (`string`, required): Search terms **in Japanese** (e.g., `"民法"`, `"窃盗罪"`, `"労働基準法 解雇"`), because the Elasticsearch index uses Kuromoji Japanese tokenization.
     - `era` (`string`, optional): Filter by **original enactment era** (not amendment era). Automatically normalizes English and Japanese:
       - `Meiji` / `明治`, `Taisho` / `大正`, `Showa` / `昭和`, `Heisei` / `平成`, `Reiwa` / `令和`
     - `law_type` (`string`, optional): Filter by law category. Automatically normalizes English, `snake_case`, and Japanese:
       - `Constitution` / `憲法`, `Act` / `法律`, `CabinetOrder` / `cabinet_order` / `政令`, `ImperialOrder` / `imperial_order` / `勅令`, `MinisterialOrdinance` / `ministerial_ordinance` / `省令` / `府省令`, `Rule` / `規則`, `Misc` / `その他`
     - `limit` (`number`, optional): Max results (`1`–`20`, default `5`).
   - Returns: Total hit count, law ID, title (with abbreviation), law number, type, enacted era/year, matched headings, and up to 3 sentence fragments.

2. **`get_law_by_id`**: Retrieve formatted law details by ID
   - Parameters: `law_id` (`string`, required)
   - Returns: Formatted Markdown with metadata and structured legal content.

3. **`get_raw_json_by_id`**: Retrieve complete raw JSON data by ID
   - Parameters: `law_id` (`string`, required)
   - Returns: `{ law_id, meta, raw_full_json }` (may be omitted for very large documents).

4. **`get_cluster_status`**: Check Elasticsearch cluster health
   - No parameters.
   - Returns: `{ status, nodes, document_count, index_name }`.

5. **`get_index_state`** *(Node.js & Rust implementations)*: Inspect detailed index statistics
   - No parameters.
   - Returns: `{ index_name, documents, store_size_bytes, shards, replicas }`.

## Testing

```bash
# Rust unit tests
cd rust_legal && cargo test

# Python tests (see pytests/README.md for details)
pytest pytests/ -v
```

## Elasticsearch Instance

> ⚠️ **ATTENTION**: The public demo Elasticsearch instance is hosted at [https://l2533584225-elasticsearch-legal-docs.hf.space](https://huggingface.co/spaces/l2533584225/elasticsearch-legal-docs). It may sleep after 30 minutes of inactivity; for production use, run your own instance.

### Running a Private Instance (Docker)

```bash
docker run -d -p 9200:9200 -p 9300:9300 \
  --name elasticsearch-legal-docs \
  lijunjie2232/elasticsearch-legal-docs:latest
```

## Project Structure

```text
legal-mcp/
├── legal_mcp/                  # Python MCP server (4 tools)
│   ├── __init__.py             # Package init, singleton config & ES client
│   ├── mcp_config.py           # Pydantic YAML config models
│   ├── mcp_util.py             # loguru setup & ES client factory
│   ├── mcp_server.py           # MCP tool implementations
│   └── mcp_runner.py           # stdio / sse / streamable-http runner
├── js_legal/                   # Node.js / TypeScript MCP server (5 tools)
│   ├── src/
│   │   ├── config.ts           # Zod + js-yaml config loader
│   │   └── index.ts            # MCP stdio server
│   ├── build/                  # Compiled JS output (`npm run build`)
│   └── package.json
├── rust_legal/                 # Rust MCP server (5 tools, rmcp)
│   ├── src/main.rs             # Config, ES client, MCP stdio server & unit tests
│   └── Cargo.toml
├── pytests/                    # Python test suite (see pytests/README.md)
├── script/                     # Data download, XML→JSON, ES import utilities
├── es_data/                    # Elasticsearch data directory
├── config.example.yaml         # Example configuration template
├── config.yaml                 # Local runtime config (gitignored)
├── install.sh                  # Python quick-install script
├── pyproject.toml              # Python metadata & dependencies
├── uv.lock                     # uv lockfile
├── run_server.py               # Alternative Python entrypoint
├── LICENSE                     # MIT License
├── README.md                   # Japanese documentation
└── README_EN.md                # This file (English)
```

## Requirements

- **Elasticsearch**: Configured with Japanese Kuromoji index mapping for legal documents
- **Node.js implementation**: Node.js 20+
- **Rust implementation**: Rust 2021 Edition (Cargo)
- **Python implementation**: Python 3.14+ (`mcp[cli]>=1.27.0`, `elasticsearch>=9.3.0`)

## License

MIT License — see [LICENSE](LICENSE) for details.

## Acknowledgments

- Legal document data from [e-Gov Law Search](https://laws.e-gov.go.jp/)
- Built with [Model Context Protocol](https://modelcontextprotocol.io/) (official Python `mcp` SDK, TypeScript `@modelcontextprotocol/sdk`, and Rust `rmcp`)
- Powered by [Elasticsearch](https://www.elastic.co/elasticsearch/)
