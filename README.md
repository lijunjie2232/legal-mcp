# 日本法律MCPサーバー (legal-mcp)

[![Python](https://img.shields.io/badge/python-3.14+-blue.svg)](https://www.python.org/downloads/)
[![Node.js](https://img.shields.io/badge/node-20+-339933.svg)](https://nodejs.org/)
[![Rust](https://img.shields.io/badge/rust-2021-orange.svg)](https://www.rust-lang.org/)
[![ライセンス](https://img.shields.io/badge/license-MIT-green.svg)](LICENSE)
[![GitHub](https://img.shields.io/badge/GitHub-repository-black.svg)](https://github.com/lijunjie2232/legal-mcp)

[![English](https://img.shields.io/badge/English-US-blue.svg)](README_EN.md)
[![日本語](https://img.shields.io/badge/日本語-JA-blue.svg)](README.md)

Elasticsearchに保存された日本の法令文書を検索・探索するためのModel Context Protocol（MCP）サーバーです。**Python**、**Node.js / TypeScript (`js_legal`)**、**Rust (`rust_legal`)** の3つの実装を提供しており、Kuromoji日本語形態素解析を活用した法令検索、全文取得、生JSONアクセス、クラスタ・インデックス監視を行うことができます。

## 実装の比較

| 実装 | ディレクトリ | トランスポート | 提供ツール数 | 設定ファイル読み込み |
| :--- | :--- | :--- | :---: | :--- |
| **Python** | `legal_mcp/` | `stdio`, `sse`, `streamable-http` | 4 | リポジトリルートの `config.yaml` |
| **Node.js / TypeScript** | `js_legal/` | `stdio` | 5 (`get_index_state` 含む) | リポジトリルートの `config.yaml` |
| **Rust** | `rust_legal/` | `stdio` | 5 (`get_index_state` 含む) | `LEGAL_MCP_CONFIG` 環境変数 → バイナリ上位階層 → `./config.yaml` |

## 主な機能

- 🔍 **日本法令検索 (`search_laws`)**: 法令名・略称・法令番号の完全/前方/ワイルドカード一致ブースト、Kuromojiマルチフィールド検索、フレーズ近接ブースト、元号・法令種別フィルタリング（英語・日本語・snake_case を自動正規化）
- 📄 **全文書取得 (`get_law_by_id`)**: 法令IDによるメタデータおよび構造化条文（見出し・条文タイトル・本文・制定文・別表見出し等）のMarkdown形式取得
- 💾 **生JSONアクセス (`get_raw_json_by_id`)**: ネスト構造を含む完全な生JSONデータ（`raw_full_json`）の取得
- 📊 **クラスタ・インデックス監視 (`get_cluster_status`, `get_index_state`)**: Elasticsearchクラスタのヘルスチェック、ノード数、文書数、ストレージサイズ、シャード/レプリカ構成の確認
- 🎯 **スマートハイライト**: 一致した見出しと最大3件の本文抜粋スニペットを自動抽出
- 🌐 **複数言語・複数トランスポート対応**: Python版は `stdio` / `sse` / `streamable-http` に対応、Node.js版およびRust版は低レイテンシな `stdio` サーバーとして動作

## インストールとビルド

### 1. Node.js / TypeScript 版 (`js_legal/`)

```bash
git clone https://github.com/lijunjie2232/legal-mcp.git
cd legal-mcp
cp config.example.yaml config.yaml

cd js_legal
npm install   # または pnpm install
npm run build # build/index.js を生成
```

### 2. Rust 版 (`rust_legal/`)

```bash
cd legal-mcp/rust_legal
cargo build --release
# 実行バイナリ: target/release/legal-mcp
```

### 3. Python 版 (`legal_mcp/`)

#### クイックインストールスクリプト
```bash
bash -c "$(curl -fsSL https://raw.githubusercontent.com/lijunjie2232/legal-mcp/refs/heads/master/install.sh)"
```

#### uv の使用（推奨）
```bash
git clone https://github.com/lijunjie2232/legal-mcp.git
cd legal-mcp
cp config.example.yaml config.yaml
uv sync
```

#### pip の使用
```bash
python -m venv .venv
source .venv/bin/activate  # Windows: .venv\Scripts\activate
pip install -e .
```

## 設定

プロジェクトルートに `config.yaml` を配置します（`config.example.yaml` をコピーして編集）：

```yaml
# Elasticsearch 接続設定
es:
  host: "https://l2533584225-elasticsearch-legal-docs.hf.space"
  # port: 9200
  # scheme: "https"
  user: "llm_searcher"
  password: "llm_searcher"

# インデックス設定
index:
  name: "legal_documents"

# ログ設定
log:
  level: "INFO"
  # file: "/path/to/logfile.log"  # ファイルロギングを有効にする場合はコメントアウトを外す
```

- `es.host` が `http://` または `https://` で始まる場合、そのURLがそのまま使用されます。それ以外の場合は `scheme`・`host`・`port` から接続先が組み立てられます（Node.js / Rust 版では未指定時 `http://localhost:9200` にフォールバック）。
- **Rust 版**では環境変数 `LEGAL_MCP_CONFIG=/path/to/config.yaml` により設定ファイルパスを明示的に指定できます。未指定時は実行ファイルの上位ディレクトリ（最大5階層）→ カレントディレクトリの `config.yaml` の順に探索します。

## 使用方法

### Node.js / TypeScript 版
```bash
cd js_legal
npm start
# または
node build/index.js
```

### Rust 版
```bash
cd rust_legal
./target/release/legal-mcp
# 設定ファイルを明示する場合
LEGAL_MCP_CONFIG=/path/to/config.yaml ./target/release/legal-mcp
```

### Python 版（コマンドライン）
```bash
# デフォルト (stdio)
legal-mcp

# トランスポート指定
legal-mcp stdio              # 標準入出力（Claude Desktop 等）
legal-mcp sse                # Server-Sent Events
legal-mcp streamable-http    # Streamable HTTP

# 代替エントリーポイント
python run_server.py stdio
python -m legal_mcp.mcp_runner stdio
```

### MCP クライアント設定例 (`mcpServers`)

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

### Python API からの利用

```python
import asyncio
from legal_mcp import search_laws, get_law_by_id, get_raw_json_by_id, get_cluster_status

async def main():
    # 日本語クエリとフィルターで法令を検索
    results = await search_laws("日本国憲法", era="Showa", law_type="Constitution", limit=5)
    print(results)

    # 法令IDからフォーマット済み詳細を取得
    law = await get_law_by_id("419AC1000000051_20260521_504AC0000000048")
    print(law)

    # 生JSONデータを取得
    raw_data = await get_raw_json_by_id("419AC1000000051_20260521_504AC0000000048")
    print(raw_data)

    # クラスタステータスを確認
    status = await get_cluster_status()
    print(status)

asyncio.run(main())
```

## 利用可能な MCP ツール

1. **`search_laws`**: 日本の法令を検索
   - パラメーター:
     - `query` (`string`, 必須): **日本語**での検索語句（例: `"民法"`, `"窃盗罪"`, `"労働基準法 解雇"`）。インデックスが Kuromoji 日本語解析を使用するため日本語での指定を推奨。
     - `era` (`string`, 任意): **当初制定時**の元号フィルター（改正年ではない点に注意）。英語・日本語どちらも自動正規化：
       - `Meiji` / `明治`, `Taisho` / `大正`, `Showa` / `昭和`, `Heisei` / `平成`, `Reiwa` / `令和`
     - `law_type` (`string`, 任意): 法令種別フィルター。英語・snake_case・日本語を自動正規化：
       - `Constitution` / `憲法`, `Act` / `法律`, `CabinetOrder` / `cabinet_order` / `政令`, `ImperialOrder` / `imperial_order` / `勅令`, `MinisterialOrdinance` / `ministerial_ordinance` / `省令` / `府省令`, `Rule` / `規則`, `Misc` / `その他`
     - `limit` (`number`, 任意): 取得件数（`1`〜`20` にクランプ、デフォルト: `5`）
   - 戻り値: 総ヒット数、法令ID、タイトル（略称含む）、法令番号、種別、制定時期、一致した見出し、最大3件の本文抜粋スニペット。

2. **`get_law_by_id`**: IDによる法令詳細の取得
   - パラメーター: `law_id` (`string`, 必須)
   - 戻り値: メタデータ（ID、法令番号、種別、制定時期、略称・カナ等）および構造化された条文テキストの Markdown 出力。

3. **`get_raw_json_by_id`**: IDによる生JSONデータの取得
   - パラメーター: `law_id` (`string`, 必須)
   - 戻り値: `law_id`、`meta`、`raw_full_json` を含む JSON（サイズ制限により一部法令では省略される場合があります）。

4. **`get_cluster_status`**: Elasticsearchクラスタのヘルス確認
   - パラメーターなし
   - 戻り値: `status`、`nodes`、`document_count`、`index_name`。

5. **`get_index_state`** *(Node.js / Rust 版)*: 法令インデックスの詳細統計を取得
   - パラメーターなし
   - 戻り値: `index_name`、`documents`、`store_size_bytes`、`shards`、`replicas`。

## テスト

```bash
# Rust ユニットテスト
cd rust_legal && cargo test

# Python テスト（詳細は pytests/README.md を参照）
pytest pytests/ -v
```

## Elasticsearch インスタンス

> ⚠️ **注意**: デモ用 Elasticsearch インスタンスは [https://l2533584225-elasticsearch-legal-docs.hf.space](https://huggingface.co/spaces/l2533584225/elasticsearch-legal-docs) で公開されています。30分間非アクティブ状態が続くとスリープする場合があるため、本番用途では独自のインスタンス構築を推奨します。

### 独自インスタンスの起動例 (Docker)

```bash
docker run -d -p 9200:9200 -p 9300:9300 \
  --name elasticsearch-legal-docs \
  lijunjie2232/elasticsearch-legal-docs:latest
```

## プロジェクト構造

```text
legal-mcp/
├── legal_mcp/                  # Python MCP サーバー実装
│   ├── __init__.py             # パッケージ初期化、シングルトン設定とESクライアント
│   ├── mcp_config.py           # Pydantic YAML設定モデル
│   ├── mcp_util.py             # loguru設定およびESクライアント生成
│   ├── mcp_server.py           # MCPツール実装 (4ツール)
│   └── mcp_runner.py           # stdio / sse / streamable-http ランナー
├── js_legal/                   # Node.js / TypeScript MCP サーバー実装 (5ツール)
│   ├── src/
│   │   ├── config.ts           # Zod + js-yaml 設定ローダー
│   │   └── index.ts            # MCP stdio サーバー実装
│   ├── build/                  # ビルド出力 (`npm run build`)
│   └── package.json
├── rust_legal/                 # Rust MCP サーバー実装 (5ツール, rmcp)
│   ├── src/main.rs             # 設定・ESクライアント・MCP stdio サーバー & ユニットテスト
│   └── Cargo.toml
├── pytests/                    # Python テストスイート (README.md 参照)
├── script/                     # データ取得・XML→JSON変換・ESインポート用スクリプト
├── es_data/                    # Elasticsearch データディレクトリ
├── config.example.yaml         # 設定テンプレート
├── config.yaml                 # 実行時設定ファイル (gitignore対象)
├── install.sh                  # Python版クイックインストールスクリプト
├── pyproject.toml              # Python パッケージ定義
├── uv.lock                     # uv ロックファイル
├── run_server.py               # Python 代替エントリーポイント
├── LICENSE                     # MIT ライセンス
├── README.md                   # このファイル (日本語)
└── README_EN.md                # 英語ドキュメント
```

## 要件

- **Elasticsearch**: 適切な Kuromoji インデックスマッピングが設定された日本法令ドキュメントインデックス
- **Node.js 版**: Node.js 20+
- **Rust 版**: Rust 2021 Edition (Cargo)
- **Python 版**: Python 3.14+ (`mcp[cli]>=1.27.0`, `elasticsearch>=9.3.0`)

## ライセンス

MIT ライセンス — 詳細は [LICENSE](LICENSE) を参照してください。

## 謝辞

- 法令文書データ: [e-Gov 法令検索](https://laws.e-gov.go.jp/)
- [Model Context Protocol](https://modelcontextprotocol.io/)（Python `mcp` SDK / TypeScript `@modelcontextprotocol/sdk` / Rust `rmcp`）
- [Elasticsearch](https://www.elastic.co/elasticsearch/)
