use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use reqwest::{Client, Method};
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    tool, tool_handler, tool_router,
    transport::stdio,
    ServerHandler, ServiceExt,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

// ---------------------------------------------------------------------------
// Config (config.yaml) — mirrors legal_mcp/mcp_config.py and js_legal/src/config.ts
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
struct EsConfig {
    host: String,
    port: u16,
    scheme: String,
    user: String,
    password: String,
}

impl Default for EsConfig {
    fn default() -> Self {
        Self {
            host: String::new(),
            port: 0,
            scheme: String::new(),
            user: "llm_searcher".into(),
            password: "llm_searcher".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
struct IndexConfig {
    name: String,
}

impl Default for IndexConfig {
    fn default() -> Self {
        Self {
            name: "legal_documents".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
struct LogConfig {
    level: String,
    file: Option<String>,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            level: "INFO".into(),
            file: None,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Config {
    es: EsConfig,
    index: IndexConfig,
    log: LogConfig,
}

impl Config {
    fn load() -> Self {
        let Some(path) = find_config() else {
            return Self::default();
        };
        match std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_yaml::from_str(&text).ok())
        {
            Some(cfg) => cfg,
            None => {
                eprintln!(
                    "WARN     | Failed to load config from {}, using defaults",
                    path.display()
                );
                Self::default()
            }
        }
    }
}

/// `LEGAL_MCP_CONFIG`, then walk up from the executable (finds `legal-mcp/config.yaml`
/// from `rust_legal/target/{debug,release}`), then the current directory.
fn find_config() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("LEGAL_MCP_CONFIG") {
        return Some(PathBuf::from(path));
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent()?.to_path_buf();
        for _ in 0..5 {
            let candidate = dir.join("config.yaml");
            if candidate.is_file() {
                return Some(candidate);
            }
            dir = dir.parent()?.to_path_buf();
        }
    }
    let candidate = PathBuf::from("config.yaml");
    candidate.is_file().then_some(candidate)
}

// ---------------------------------------------------------------------------
// Minimal stderr/file logger (keeps stdout clean for the MCP transport)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    fn parse(s: &str) -> Self {
        match s.to_ascii_uppercase().as_str() {
            "DEBUG" | "TRACE" => Self::Debug,
            "WARNING" | "WARN" => Self::Warn,
            "ERROR" | "CRITICAL" => Self::Error,
            _ => Self::Info,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

#[derive(Clone)]
struct Logger {
    level: Level,
    file: Option<Arc<Mutex<File>>>,
}

impl Logger {
    fn new(cfg: &LogConfig) -> Self {
        let file = cfg.file.as_ref().and_then(|path| {
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|e| eprintln!("WARN     | Cannot open log file {path}: {e}"))
                .ok()
        });
        Self {
            level: Level::parse(&cfg.level),
            file: file.map(|f| Arc::new(Mutex::new(f))),
        }
    }

    fn log(&self, level: Level, msg: &str) {
        if level < self.level {
            return;
        }
        let line = format!("{: <8} | {}", level.label(), msg);
        eprintln!("{line}");
        if let Some(file) = &self.file {
            if let Ok(mut file) = file.lock() {
                let _ = writeln!(file, "{line}");
            }
        }
    }

    fn debug(&self, msg: &str) {
        self.log(Level::Debug, msg);
    }
    fn info(&self, msg: &str) {
        self.log(Level::Info, msg);
    }
    fn warn(&self, msg: &str) {
        self.log(Level::Warn, msg);
    }
    fn error(&self, msg: &str) {
        self.log(Level::Error, msg);
    }
}

// ---------------------------------------------------------------------------
// Elasticsearch client — plain HTTP, only the endpoints the server needs
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct EsClient {
    http: Client,
    base: String,
    index: String,
    user: String,
    password: String,
}

impl EsClient {
    fn new(es: &EsConfig, index: &str) -> Self {
        let base = if es.host.contains("://") {
            es.host.clone()
        } else {
            let scheme = if es.scheme.is_empty() {
                "http"
            } else {
                &es.scheme
            };
            let host = if es.host.is_empty() {
                "localhost"
            } else {
                &es.host
            };
            let port = if es.port == 0 { 9200 } else { es.port };
            format!("{scheme}://{host}:{port}")
        };
        Self {
            http: Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap_or_default(),
            base: base.trim_end_matches('/').to_string(),
            index: index.to_string(),
            user: es.user.clone(),
            password: es.password.clone(),
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{}", self.base, path.trim_start_matches('/'))
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<reqwest::Response, String> {
        let mut request = self
            .http
            .request(method, self.url(path))
            .basic_auth(&self.user, Some(&self.password));
        if let Some(body) = body {
            request = request.json(body);
        }
        request
            .send()
            .await
            .map_err(|e| format!("Failed to reach Elasticsearch at {}: {e}", self.base))
    }

    async fn json(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, String> {
        let response = self.send(method, path, body).await?;
        let status = response.status();
        let text = response.text().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(format!(
                "Elasticsearch returned HTTP {} for {}: {}",
                status.as_u16(),
                path,
                text.trim()
            ));
        }
        // ponytail: ids/index names go into the path verbatim; law ids are URL-safe
        // in this dataset. Percent-encode if arbitrary ids ever show up.
        serde_json::from_str(&text).map_err(|e| format!("Invalid JSON from Elasticsearch: {e}"))
    }
}

// ---------------------------------------------------------------------------
// Tools
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize, JsonSchema)]
struct SearchArgs {
    /// 日本語の法令用語・法令名・略称・法令番号による簡潔なスペース区切りキーワード（例：'日本国憲法', '労働基準法 解雇予告', '民法 賃貸借 敷金', '個人情報保護'）。長い会話文ではなく簡潔な法律用語で指定してください。
    query: String,
    /// 制定時の元号による任意フィルタ。指定可能な値：'Meiji'（明治）, 'Taisho'（大正）, 'Showa'（昭和）, 'Heisei'（平成）, 'Reiwa'（令和）。民法（Meiji）や労働基準法（Showa）など現行法でも古い元号で登録されているため、明示的に必要な場合以外は省略してください。
    era: Option<String>,
    /// 法令種別による任意フィルタ。指定可能な値：'Constitution'（憲法）, 'Act'（法律）, 'CabinetOrder'（政令）, 'ImperialOrder'（勅令）, 'MinisterialOrdinance'（府省令）, 'Rule'（規則）, 'Misc'（その他）。明示的に必要な場合以外は省略してください。
    law_type: Option<String>,
    /// 取得する最大件数（1〜20、デフォルトは5）。
    #[serde(default = "default_limit")]
    limit: usize,
}

fn default_limit() -> usize {
    5
}

#[derive(Debug, Deserialize, JsonSchema)]
struct LawIdArgs {
    /// search_laws で取得した法令のユニークID（例：'419AC1000000051_20260521_504AC0000000048'）。
    law_id: String,
}

const CONTENT_SEARCH_FIELDS: [&str; 6] = [
    "legal_content.article_caption^3",
    "legal_content.article_title^2",
    "legal_content.sentence^1.5",
    "legal_content.enact_statement",
    "legal_content.appdx_table_title",
    "legal_content.fig_struct_title",
];

fn normalize_era(era: Option<&str>) -> Option<String> {
    let cleaned = era?.trim();
    if cleaned.is_empty() {
        return None;
    }
    let normalized = match cleaned.to_ascii_lowercase().as_str() {
        "meiji" => "Meiji",
        "taisho" => "Taisho",
        "showa" => "Showa",
        "heisei" => "Heisei",
        "reiwa" => "Reiwa",
        _ => match cleaned {
            "明治" => "Meiji",
            "大正" => "Taisho",
            "昭和" => "Showa",
            "平成" => "Heisei",
            "令和" => "Reiwa",
            other => other,
        },
    };
    Some(normalized.to_string())
}

fn normalize_law_type(law_type: Option<&str>) -> Option<String> {
    let cleaned = law_type?.trim();
    if cleaned.is_empty() {
        return None;
    }
    let normalized = match cleaned.to_ascii_lowercase().as_str() {
        "constitution" => "Constitution",
        "act" => "Act",
        "cabinetorder" | "cabinet_order" => "CabinetOrder",
        "imperialorder" | "imperial_order" => "ImperialOrder",
        "ministerialordinance" | "ministerial_ordinance" => "MinisterialOrdinance",
        "rule" => "Rule",
        "misc" => "Misc",
        _ => match cleaned {
            "憲法" => "Constitution",
            "法律" => "Act",
            "政令" => "CabinetOrder",
            "勅令" => "ImperialOrder",
            "省令" | "府省令" => "MinisterialOrdinance",
            "規則" => "Rule",
            "その他" => "Misc",
            other => other,
        },
    };
    Some(normalized.to_string())
}

fn escape_wildcard(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' | '*' | '?' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

fn strip_highlight_tags(text: &str) -> String {
    text.replace("<em>", "").replace("</em>", "")
}

fn build_search_body(query: &str, era: Option<&str>, law_type: Option<&str>) -> Value {
    let mut tokens: Vec<&str> = Vec::new();
    for token in query.split(|c: char| c.is_whitespace() || c == '\u{3000}') {
        if !token.is_empty() && !tokens.contains(&token) {
            tokens.push(token);
        }
    }

    let mut should_clauses = vec![
        // Exact keyword matches on law title / abbreviation / law number
        json!({ "term": { "meta.LawTitle_Kanji": { "value": query, "boost": 15.0 } } }),
        json!({ "term": { "meta.LawTitle_Abbrev": { "value": query, "boost": 12.0 } } }),
        json!({ "term": { "meta.LawNum": { "value": query, "boost": 12.0 } } }),
        json!({ "term": { "meta.LawTitle_Kana": { "value": query, "boost": 10.0 } } }),
        // Full-text search on Kuromoji-analyzed legal content fields
        json!({
            "multi_match": {
                "query": query,
                "fields": CONTENT_SEARCH_FIELDS,
                "type": "best_fields",
                "tie_breaker": 0.3,
                "minimum_should_match": "2<75%"
            }
        }),
        // Phrase proximity boost for multi-term legal concepts
        json!({
            "multi_match": {
                "query": query,
                "fields": [
                    "legal_content.article_caption^4",
                    "legal_content.sentence^2"
                ],
                "type": "phrase",
                "slop": 5
            }
        }),
    ];

    // Partial keyword matches on title/abbreviation/law number (keyword fields are not tokenized)
    for token in tokens.into_iter().take(5) {
        if token.chars().count() >= 2 {
            let pattern = format!("*{}*", escape_wildcard(token));
            should_clauses.push(json!({ "wildcard": { "meta.LawTitle_Kanji": { "value": pattern, "boost": 6.0 } } }));
            should_clauses.push(json!({ "wildcard": { "meta.LawTitle_Abbrev": { "value": pattern, "boost": 5.0 } } }));
            should_clauses.push(json!({ "wildcard": { "meta.LawTitle_Kana": { "value": pattern, "boost": 4.0 } } }));
            should_clauses.push(json!({ "wildcard": { "meta.LawNum": { "value": pattern, "boost": 4.0 } } }));
        }
    }

    let mut filters = Vec::new();
    if let Some(era) = era {
        filters.push(json!({ "term": { "meta.Era": era } }));
    }
    if let Some(law_type) = law_type {
        filters.push(json!({ "term": { "meta.LawType": law_type } }));
    }

    json!({
        "_source": { "excludes": ["raw_full_json"] },
        "query": {
            "bool": {
                "should": should_clauses,
                "minimum_should_match": 1,
                "filter": filters
            }
        },
        "highlight": {
            "fields": {
                "legal_content.sentence": {
                    "fragment_size": 300,
                    "number_of_fragments": 3,
                    "no_match_size": 300
                },
                "legal_content.article_caption": {
                    "fragment_size": 150,
                    "number_of_fragments": 3
                },
                "legal_content.article_title": {
                    "fragment_size": 150,
                    "number_of_fragments": 2
                }
            },
            "pre_tags": ["<em>"],
            "post_tags": ["</em>"]
        }
    })
}

fn as_str(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

/// Like JS `value || default`: empty/absent strings fall back too.
fn as_str_or<'a>(value: &'a Value, default: &'a str) -> &'a str {
    match value.as_str() {
        Some(value) if !value.is_empty() => value,
        _ => default,
    }
}

/// String form that also renders numbers (e.g. `meta.Year`).
fn display(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn truncate(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

/// Collect matched article captions/titles from highlights, tags stripped.
fn matched_headings(hit: &Value) -> Vec<String> {
    let mut headings = Vec::new();
    for field in [
        "legal_content.article_caption",
        "legal_content.article_title",
    ] {
        if let Some(fragments) = hit["highlight"][field].as_array() {
            for frag in fragments {
                if let Some(text) = frag.as_str() {
                    let cleaned = strip_highlight_tags(text).trim().to_string();
                    if !cleaned.is_empty() && !headings.contains(&cleaned) {
                        headings.push(cleaned);
                    }
                }
            }
        }
    }
    headings
}

/// Highlighted sentence fragments joined cleanly, tags stripped; falls back to headings or start of sentence.
fn snippet(hit: &Value) -> String {
    let sentence_frags: Vec<String> = hit["highlight"]["legal_content.sentence"]
        .as_array()
        .map(|fragments| {
            fragments
                .iter()
                .filter_map(Value::as_str)
                .map(|s| strip_highlight_tags(s).trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    if !sentence_frags.is_empty() {
        return sentence_frags.join(" ... ");
    }

    let headings = matched_headings(hit);
    if !headings.is_empty() {
        return headings.join(" / ");
    }

    let sentence = as_str(&hit["_source"]["legal_content"]["sentence"]);
    if sentence.is_empty() {
        "内容なし".into()
    } else {
        format!("{}...", truncate(sentence, 300))
    }
}

#[derive(Clone)]
struct LegalServer {
    es: EsClient,
    log: Logger,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl LegalServer {
    fn new(es: EsClient, log: Logger) -> Self {
        Self {
            es,
            log,
            tool_router: Self::tool_router(),
        }
    }

    #[tool(
        description = "日本のe-Gov法令データベース（日本語・Kuromojiインデックス）から法令・条文を検索します。法的根拠や正確な法令名・条文を調べる際に使用してください。精度を高めるため：(1) ユーザー言語にかかわらず必ず日本語の法令用語・法令名で検索する、(2) 長い会話文ではなく簡潔なスペース区切りキーワードを使う（例：'労働基準法 解雇予告', '民法 賃貸借 敷金'）、(3) era・law_typeは明示的に必要な場合のみ指定する（eraは改正年ではなく制定時の元号であり、民法はMeiji、労働基準法はShowaです）。検索結果には法令ID・メタデータ・該当見出し・最大3件の本文抜粋が含まれます。全文が必要な場合は取得したlaw_idでget_law_by_idを呼び出してください。"
    )]
    async fn search_laws(
        &self,
        Parameters(args): Parameters<SearchArgs>,
    ) -> Result<String, String> {
        let cleaned_query = args.query.trim();
        if cleaned_query.is_empty() {
            return Ok(
                "検索キーワードが空です。日本語の法令用語または法令名を指定してください。".into(),
            );
        }

        let normalized_era = normalize_era(args.era.as_deref());
        let normalized_law_type = normalize_law_type(args.law_type.as_deref());
        let clamped_limit = args.limit.clamp(1, 20);

        self.log.info(&format!(
            "Searching for: '{}' (Era: {:?}, Type: {:?}, Limit: {})",
            cleaned_query, normalized_era, normalized_law_type, clamped_limit
        ));

        let body = build_search_body(
            cleaned_query,
            normalized_era.as_deref(),
            normalized_law_type.as_deref(),
        );

        let path = format!("{}/_search?size={}", self.es.index, clamped_limit);
        let response = self.es.json(Method::POST, &path, Some(&body)).await?;
        let hits = response["hits"]["hits"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let total_hits = response["hits"]["total"]["value"]
            .as_u64()
            .or_else(|| response["hits"]["total"].as_u64())
            .unwrap_or(hits.len() as u64);
        self.log.info(&format!(
            "Search returned {} of {} total results",
            hits.len(),
            total_hits
        ));

        if hits.is_empty() {
            return Ok("一致する法令が見つかりませんでした。".into());
        }

        let mut results = vec![format!(
            "該当法令: {}件（上位{}件を表示）",
            total_hits,
            hits.len()
        )];

        for hit in &hits {
            let meta = &hit["_source"]["meta"];
            let base_title = as_str_or(&meta["LawTitle_Kanji"], "名称不明");
            let abbrev = as_str(&meta["LawTitle_Abbrev"]);
            let title = if abbrev.is_empty() {
                base_title.to_string()
            } else {
                format!("{base_title} ({abbrev})")
            };
            let law_num = as_str_or(&meta["LawNum"], "番号不明");
            let law_type_val = as_str_or(&meta["LawType"], "不明");
            let era_str = as_str(&meta["Era"]);
            let year_str = display(&meta["Year"]);
            let era_display = format!("{era_str} {year_str}").trim().to_string();
            let era_display = if era_display.is_empty() {
                "不明".to_string()
            } else {
                era_display
            };

            let headings = matched_headings(hit);
            let has_sentence_highlight = hit["highlight"]["legal_content.sentence"]
                .as_array()
                .is_some_and(|a| !a.is_empty());

            let mut lines = vec![
                format!("ID: {}", as_str(&hit["_source"]["law_id"])),
                format!("タイトル: {title}"),
                format!("法令番号: {law_num}"),
                format!("種別: {law_type_val} | 制定時期: {era_display}"),
            ];
            if !headings.is_empty() && has_sentence_highlight {
                lines.push(format!("該当見出し: {}", headings.join(" / ")));
            }
            lines.push(format!("内容抜粋: {}", snippet(hit)));
            lines.push("---".to_string());
            results.push(lines.join("\n"));
        }

        Ok(results.join("\n\n"))
    }

    #[tool(
        description = "search_lawsで取得した法令IDに基づいて、特定の日本の法令の全文およびメタデータを取得します。主要な法律は長文になるため、search_lawsで対象法令を特定した後に使用してください。"
    )]
    async fn get_law_by_id(
        &self,
        Parameters(args): Parameters<LawIdArgs>,
    ) -> Result<String, String> {
        let law_id = args.law_id;
        self.log.info(&format!("Retrieving law: {law_id}"));

        let path = format!("{}/_doc/{}", self.es.index, law_id);
        let response = self.es.json(Method::GET, &path, None).await?;
        let source = &response["_source"];
        let meta = &source["meta"];
        let content = &source["legal_content"];

        let mut output = vec![
            format!("# {}", as_str_or(&meta["LawTitle_Kanji"], "名称不明")),
            format!("ID: {law_id}"),
            format!("法令番号: {}", as_str(&meta["LawNum"])),
            format!("種別: {}", as_str(&meta["LawType"])),
            format!(
                "制定時期: {} {}",
                as_str(&meta["Era"]),
                display(&meta["Year"])
            ),
        ];
        if let Some(abbrev) = meta["LawTitle_Abbrev"].as_str().filter(|v| !v.is_empty()) {
            output.push(format!("略称: {abbrev}"));
        }
        if let Some(kana) = meta["LawTitle_Kana"].as_str().filter(|v| !v.is_empty()) {
            output.push(format!("読み: {kana}"));
        }
        output.push("\n## 法令内容\n".to_string());

        for (field, label) in [
            ("article_title", "条文タイトル"),
            ("article_caption", "条文見出し"),
            ("sentence", "本文"),
            ("enact_statement", "制定文"),
            ("appdx_table_title", "別表タイトル"),
        ] {
            if let Some(value) = content[field].as_str().filter(|v| !v.is_empty()) {
                output.push(format!("### {label}"));
                output.push(value.to_string());
                output.push(String::new());
            }
        }

        if source["raw_full_json"]["omitted"].as_bool() == Some(true) {
            output.push(
                "\n*注: このドキュメントの完全なRaw JSON構造は、サイズ制限のため省略されました。*"
                    .to_string(),
            );
        }

        Ok(output.join("\n"))
    }

    #[tool(
        description = "法令データベース（Elasticsearchクラスタ）の稼働状況とドキュメント数を確認する診断用ツールです。ユーザーへの法的回答には使用しないでください。"
    )]
    async fn get_cluster_status(&self) -> Result<String, String> {
        self.log.info("Checking cluster status");
        let health = self.es.json(Method::GET, "_cluster/health", None).await?;
        let count_path = format!("{}/_count", self.es.index);
        let count = self.es.json(Method::GET, &count_path, None).await?;

        let status = json!({
            "status": health["status"],
            "nodes": health["number_of_nodes"],
            "document_count": count["count"],
            "index_name": self.es.index,
        });
        Ok(serde_json::to_string_pretty(&status).unwrap_or_default())
    }

    #[tool(
        description = "法令インデックスの統計情報（件数・容量・シャード数）を取得する診断用ツールです。ユーザーへの法的回答には使用しないでください。"
    )]
    async fn get_index_state(&self) -> Result<String, String> {
        self.log.info("Querying index state");

        let exists = self
            .es
            .send(Method::HEAD, &self.es.index, None)
            .await?
            .status()
            .is_success();
        if !exists {
            return Err(format!("Index '{}' does not exist.", self.es.index));
        }

        let stats_path = format!("{}/_stats", self.es.index);
        let stats = self.es.json(Method::GET, &stats_path, None).await?;
        let total = &stats["indices"][self.es.index.as_str()]["total"];

        let settings_path = format!("{}/_settings", self.es.index);
        let settings = self.es.json(Method::GET, &settings_path, None).await?;
        let index_settings = &settings[self.es.index.as_str()]["settings"]["index"];

        let state = json!({
            "index_name": self.es.index,
            "documents": total["docs"]["count"],
            "store_size_bytes": total["store"]["size_in_bytes"],
            "shards": index_settings["number_of_shards"],
            "replicas": index_settings["number_of_replicas"],
        });
        Ok(serde_json::to_string_pretty(&state).unwrap_or_default())
    }

    #[tool(
        description = "指定された法令の未加工のe-Gov JSON構造を取得します。条・項・号の厳密な階層構造が必要な場合のみ使用してください（データが大きく、大規模法令では省略されている場合があります）。通常はget_law_by_idを優先してください。"
    )]
    async fn get_raw_json_by_id(
        &self,
        Parameters(args): Parameters<LawIdArgs>,
    ) -> Result<String, String> {
        let law_id = args.law_id;
        self.log
            .info(&format!("Retrieving raw JSON for law: {law_id}"));

        let path = format!("{}/_doc/{}", self.es.index, law_id);
        let response = self.es.json(Method::GET, &path, None).await?;
        let source = &response["_source"];
        let raw_full_json = &source["raw_full_json"];
        let meta = &source["meta"];

        let value = if raw_full_json.as_object().is_none_or(|o| o.is_empty()) {
            json!({
                "law_id": law_id,
                "error": "raw_full_json field is empty or not available",
                "meta": meta,
            })
        } else if raw_full_json["omitted"].as_bool() == Some(true) {
            json!({
                "law_id": law_id,
                "error": "raw_full_json was omitted due to size constraints",
                "note": "This document's full JSON structure was not stored",
                "meta": meta,
            })
        } else {
            json!({
                "law_id": law_id,
                "meta": meta,
                "raw_full_json": raw_full_json,
            })
        };

        Ok(serde_json::to_string_pretty(&value).unwrap_or_default())
    }
}

#[tool_handler(router = self.tool_router, name = "legal-mcp-server", version = "1.0.0")]
impl ServerHandler for LegalServer {}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::load();
    let log = Logger::new(&config.log);
    let es = EsClient::new(&config.es, &config.index.name);

    log.info("Legal MCP Server starting");
    log.debug(&format!("Elasticsearch: {} (index: {})", es.base, es.index));
    log_index_state(&es, &log).await;

    let server = LegalServer::new(es, log);
    let service = server.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}

/// Startup probe, mirrors the Python/JS servers; never fatal.
async fn log_index_state(es: &EsClient, log: &Logger) {
    match es.send(Method::HEAD, &es.index, None).await {
        Ok(response) if response.status().is_success() => {
            let stats_path = format!("{}/_stats", es.index);
            if let Ok(stats) = es.json(Method::GET, &stats_path, None).await {
                let total = &stats["indices"][es.index.as_str()]["total"];
                log.info(&format!(
                    "Elasticsearch index '{}' state: documents={}, store_size={} bytes",
                    es.index, total["docs"]["count"], total["store"]["size_in_bytes"]
                ));
            }
        }
        Ok(_) => log.warn(&format!("Index '{}' does not exist", es.index)),
        Err(e) => log.error(&format!("Failed to reach Elasticsearch: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_base_url_like_python_and_js() {
        let mut es = EsConfig::default();
        assert_eq!(EsClient::new(&es, "i").base, "http://localhost:9200");

        es.host = "http://es.local".into();
        assert_eq!(EsClient::new(&es, "i").base, "http://es.local");

        es.host = "es.local".into();
        es.scheme = "https".into();
        es.port = 9243;
        assert_eq!(EsClient::new(&es, "i").base, "https://es.local:9243");

        es.port = 0;
        assert_eq!(EsClient::new(&es, "i").base, "https://es.local:9200");
    }

    #[test]
    fn snippet_strips_highlight_tags_and_falls_back() {
        let hit = json!({
            "highlight": {"legal_content.sentence": ["a <em>憲法</em> b", "c <em>改正</em> d"]},
            "_source": {"legal_content": {"sentence": "fallback"}}
        });
        assert_eq!(snippet(&hit), "a 憲法 b ... c 改正 d");

        let hit = json!({"_source": {"legal_content": {"sentence": "本文だけ"}}});
        assert_eq!(snippet(&hit), "本文だけ...");

        let hit = json!({"_source": {}});
        assert_eq!(snippet(&hit), "内容なし");
    }

    #[test]
    fn normalizes_japanese_and_english_filters() {
        assert_eq!(normalize_era(Some("令和")), Some("Reiwa".into()));
        assert_eq!(normalize_era(Some("showa")), Some("Showa".into()));
        assert_eq!(normalize_era(Some("  ")), None);

        assert_eq!(normalize_law_type(Some("法律")), Some("Act".into()));
        assert_eq!(
            normalize_law_type(Some("府省令")),
            Some("MinisterialOrdinance".into())
        );
        assert_eq!(
            normalize_law_type(Some("cabinet_order")),
            Some("CabinetOrder".into())
        );
    }

    #[test]
    fn build_search_body_includes_title_wildcards_phrase_and_excludes_raw_json() {
        let body = build_search_body("労働基準法 解雇予告", Some("Showa"), Some("Act"));
        assert_eq!(body["_source"]["excludes"], json!(["raw_full_json"]));
        assert_eq!(body["query"]["bool"]["filter"].as_array().unwrap().len(), 2);
        let should = body["query"]["bool"]["should"].as_array().unwrap();
        assert!(should
            .iter()
            .any(|c| c["wildcard"]["meta.LawTitle_Kanji"]["value"] == "*労働基準法*"));
        assert!(should
            .iter()
            .any(|c| c["multi_match"]["type"] == "phrase"));
    }

    #[test]
    fn missing_meta_fields_fall_back_like_js() {
        let meta = json!({"LawTitle_Kanji": "", "LawNum": null});
        assert_eq!(as_str_or(&meta["LawTitle_Kanji"], "名称不明"), "名称不明");
        assert_eq!(as_str_or(&meta["LawNum"], "番号不明"), "番号不明");
        assert_eq!(as_str_or(&json!("税法"), "名称不明"), "税法");
    }

    #[test]
    fn config_defaults_and_yaml_overrides() {
        let cfg: Config =
            serde_yaml::from_str("es:\n  host: http://es\nindex:\n  name: laws\n").unwrap();
        assert_eq!(cfg.es.host, "http://es");
        assert_eq!(cfg.es.user, "llm_searcher");
        assert_eq!(cfg.index.name, "laws");
        assert_eq!(cfg.log.level, "INFO");
    }
}
