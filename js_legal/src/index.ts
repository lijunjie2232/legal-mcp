import { Server } from "@modelcontextprotocol/sdk/server/index.js";
import { StdioServerTransport } from "@modelcontextprotocol/sdk/server/stdio.js";
import {
  CallToolRequestSchema,
  ListToolsRequestSchema,
  ErrorCode,
  McpError,
} from "@modelcontextprotocol/sdk/types.js";
import { Client } from "@elastic/elasticsearch";
import { loadConfig } from "./config.js";
import winston from "winston";

const config = loadConfig();

const logger = winston.createLogger({
  level: config.log.level.toLowerCase(),
  format: winston.format.combine(
    winston.format.timestamp(),
    winston.format.json()
  ),
  transports: [
    new winston.transports.Console({
      format: winston.format.simple(),
      stderrLevels: ['info', 'error', 'warn', 'debug'],
    }),
    ...(config.log.file ? [new winston.transports.File({ filename: config.log.file })] : [])
  ],
});

// Configure Elasticsearch client
let esNode: string;
if (config.es.host.includes("://")) {
  esNode = config.es.host;
  // If a port is specified in config but not in the host string, we could append it,
  // but usually if someone provides a full URL in 'host', they expect it to be used as is.
} else {
  const scheme = config.es.scheme || "http";
  const port = config.es.port && config.es.port !== 0 ? `:${config.es.port}` : ":9200";
  esNode = `${scheme}://${config.es.host || "localhost"}${port}`;
}

const esClient = new Client({
  node: esNode || "http://localhost:9200",
  auth: {
    username: config.es.user,
    password: config.es.password,
  },
});

const INDEX_NAME = config.index.name;

const ERA_MAP: Record<string, string> = {
  "明治": "Meiji",
  "meiji": "Meiji",
  "大正": "Taisho",
  "taisho": "Taisho",
  "昭和": "Showa",
  "showa": "Showa",
  "平成": "Heisei",
  "heisei": "Heisei",
  "令和": "Reiwa",
  "reiwa": "Reiwa",
};

const LAW_TYPE_MAP: Record<string, string> = {
  "憲法": "Constitution",
  "constitution": "Constitution",
  "法律": "Act",
  "act": "Act",
  "政令": "CabinetOrder",
  "cabinetorder": "CabinetOrder",
  "cabinet_order": "CabinetOrder",
  "勅令": "ImperialOrder",
  "imperialorder": "ImperialOrder",
  "imperial_order": "ImperialOrder",
  "省令": "MinisterialOrdinance",
  "府省令": "MinisterialOrdinance",
  "ministerialordinance": "MinisterialOrdinance",
  "ministerial_ordinance": "MinisterialOrdinance",
  "規則": "Rule",
  "rule": "Rule",
  "その他": "Misc",
  "misc": "Misc",
};

const CONTENT_SEARCH_FIELDS = [
  "legal_content.article_caption^3",
  "legal_content.article_title^2",
  "legal_content.sentence^1.5",
  "legal_content.enact_statement",
  "legal_content.appdx_table_title",
  "legal_content.fig_struct_title",
];

function normalizeEra(era?: string): string | undefined {
  if (!era) return undefined;
  const cleaned = era.trim();
  if (!cleaned) return undefined;
  return ERA_MAP[cleaned.toLowerCase()] ?? ERA_MAP[cleaned] ?? cleaned;
}

function normalizeLawType(lawType?: string): string | undefined {
  if (!lawType) return undefined;
  const cleaned = lawType.trim();
  if (!cleaned) return undefined;
  return LAW_TYPE_MAP[cleaned.toLowerCase()] ?? LAW_TYPE_MAP[cleaned] ?? cleaned;
}

function escapeWildcard(value: string): string {
  return value.replace(/\\/g, "\\\\").replace(/\*/g, "\\*").replace(/\?/g, "\\?");
}

function stripHighlightTags(text: string): string {
  return text.replace(/<em>/g, "").replace(/<\/em>/g, "");
}

function buildSearchBody(query: string, era?: string, lawType?: string): any {
  const seen = new Set<string>();
  const tokens: string[] = [];
  for (const token of query.split(/[\s\u3000]+/)) {
    if (token && !seen.has(token)) {
      seen.add(token);
      tokens.push(token);
    }
  }

  const shouldClauses: any[] = [
    // Exact keyword matches on law title / abbreviation / law number
    { term: { "meta.LawTitle_Kanji": { value: query, boost: 15.0 } } },
    { term: { "meta.LawTitle_Abbrev": { value: query, boost: 12.0 } } },
    { term: { "meta.LawNum": { value: query, boost: 12.0 } } },
    { term: { "meta.LawTitle_Kana": { value: query, boost: 10.0 } } },
    // Full-text search on Kuromoji-analyzed legal content fields
    {
      multi_match: {
        query,
        fields: CONTENT_SEARCH_FIELDS,
        type: "best_fields",
        tie_breaker: 0.3,
        minimum_should_match: "2<75%",
      },
    },
    // Phrase proximity boost for multi-term legal concepts
    {
      multi_match: {
        query,
        fields: [
          "legal_content.article_caption^4",
          "legal_content.sentence^2",
        ],
        type: "phrase",
        slop: 5,
      },
    },
  ];

  // Partial keyword matches on title/abbreviation/law number (keyword fields are not tokenized)
  for (const token of tokens.slice(0, 5)) {
    if (token.length >= 2) {
      const pattern = `*${escapeWildcard(token)}*`;
      shouldClauses.push(
        { wildcard: { "meta.LawTitle_Kanji": { value: pattern, boost: 6.0 } } },
        { wildcard: { "meta.LawTitle_Abbrev": { value: pattern, boost: 5.0 } } },
        { wildcard: { "meta.LawTitle_Kana": { value: pattern, boost: 4.0 } } },
        { wildcard: { "meta.LawNum": { value: pattern, boost: 4.0 } } }
      );
    }
  }

  const filters: any[] = [];
  if (era) {
    filters.push({ term: { "meta.Era": era } });
  }
  if (lawType) {
    filters.push({ term: { "meta.LawType": lawType } });
  }

  return {
    _source: { excludes: ["raw_full_json"] },
    query: {
      bool: {
        should: shouldClauses,
        minimum_should_match: 1,
        filter: filters,
      },
    },
    highlight: {
      fields: {
        "legal_content.sentence": {
          fragment_size: 300,
          number_of_fragments: 3,
          no_match_size: 300,
        },
        "legal_content.article_caption": {
          fragment_size: 150,
          number_of_fragments: 3,
        },
        "legal_content.article_title": {
          fragment_size: 150,
          number_of_fragments: 2,
        },
      },
      pre_tags: ["<em>"],
      post_tags: ["</em>"],
    },
  };
}

class LegalMcpServer {
  private server: Server;

  constructor() {
    this.server = new Server(
      {
        name: "legal-mcp-server",
        version: "1.0.0",
      },
      {
        capabilities: {
          tools: {},
        },
      }
    );

    this.setupToolHandlers();
    
    // Error handling
    this.server.onerror = (error) => logger.error("[MCP Error]", error);
    process.on('SIGINT', async () => {
      await this.server.close();
      process.exit(0);
    });
  }

  private setupToolHandlers() {
    this.server.setRequestHandler(ListToolsRequestSchema, async () => {
      logger.info('[LegalMCP] === LIST TOOLS REQUEST RECEIVED ===');
      const tools = [
        {
          name: "search_laws",
          description:
            "日本のe-Gov法令データベース（日本語・Kuromojiインデックス）から法令・条文を検索します。法的根拠や正確な法令名・条文を調べる際に使用してください。精度を高めるため：(1) ユーザー言語にかかわらず必ず日本語の法令用語・法令名で検索する、(2) 長い会話文ではなく簡潔なスペース区切りキーワードを使う（例：'労働基準法 解雇予告', '民法 賃貸借 敷金'）、(3) era・law_typeは明示的に必要な場合のみ指定する（eraは改正年ではなく制定時の元号であり、民法はMeiji、労働基準法はShowaです）。検索結果には法令ID・メタデータ・該当見出し・最大3件の本文抜粋が含まれます。全文が必要な場合は取得したlaw_idでget_law_by_idを呼び出してください。",
          inputSchema: {
            type: "object",
            properties: {
              query: {
                type: "string",
                description:
                  "日本語の法令用語・法令名・略称・法令番号による簡潔なスペース区切りキーワード（例：'日本国憲法', '労働基準法 解雇予告', '民法 損害賠償', '個人情報保護'）。長い会話文は避けてください。",
              },
              era: {
                type: "string",
                description:
                  "制定時の元号による任意フィルタ。指定可能な値：'Meiji'（明治）, 'Taisho'（大正）, 'Showa'（昭和）, 'Heisei'（平成）, 'Reiwa'（令和）。現行法でも古い元号で登録されているため、明示的に必要な場合以外は省略してください。",
              },
              law_type: {
                type: "string",
                description:
                  "法令種別による任意フィルタ。指定可能な値：'Constitution'（憲法）, 'Act'（法律）, 'CabinetOrder'（政令）, 'ImperialOrder'（勅令）, 'MinisterialOrdinance'（府省令）, 'Rule'（規則）, 'Misc'（その他）。明示的に必要な場合以外は省略してください。",
              },
              limit: {
                type: "number",
                description: "取得する最大件数（1〜20、デフォルトは5）。",
                default: 5,
              },
            },
            required: ["query"],
          },
        },
        {
          name: "get_law_by_id",
          description:
            "search_lawsで取得した法令IDに基づいて、特定の日本の法令の全文およびメタデータを取得します。主要な法律は長文になるため、search_lawsで対象法令を特定した後に使用してください。",
          inputSchema: {
            type: "object",
            properties: {
              law_id: {
                type: "string",
                description:
                  "search_lawsで取得した法令のユニークID（例：'419AC1000000051_20260521_504AC0000000048'）。",
              },
            },
            required: ["law_id"],
          },
        },
        {
          name: "get_cluster_status",
          description:
            "法令データベース（Elasticsearchクラスタ）の稼働状況とドキュメント数を確認する診断用ツールです。ユーザーへの法的回答には使用しないでください。",
          inputSchema: {
            type: "object",
            properties: {},
          },
        },
        {
          name: "get_index_state",
          description:
            "法令インデックスの統計情報（件数・容量・シャード数）を取得する診断用ツールです。ユーザーへの法的回答には使用しないでください。",
          inputSchema: {
            type: "object",
            properties: {},
          },
        },
        {
          name: "get_raw_json_by_id",
          description:
            "指定された法令の未加工のe-Gov JSON構造を取得します。条・項・号の厳密な階層構造が必要な場合のみ使用してください（データが大きく、大規模法令では省略されている場合があります）。通常はget_law_by_idを優先してください。",
          inputSchema: {
            type: "object",
            properties: {
              law_id: {
                type: "string",
                description:
                  "search_lawsで取得した法令のユニークID（例：'419AC1000000051_20260521_504AC0000000048'）。",
              },
            },
            required: ["law_id"],
          },
        },
      ];
      logger.info('[LegalMCP] Returning tools:', {
        count: tools.length,
        toolNames: tools.map(t => t.name)
      });
      return { tools };
    });

    this.server.setRequestHandler(CallToolRequestSchema, async (request) => {
      const toolName = request.params.name;
      const args = request.params.arguments;
      
      logger.info('[LegalMCP] === TOOL CALL REQUEST RECEIVED ===', {
        toolName,
        arguments: args,
        timestamp: new Date().toISOString()
      });
      
      const startTime = Date.now();
      
      try {
        let result;
        switch (toolName) {
          case "search_laws":
            result = await this.handleSearchLaws(args);
            break;
          case "get_law_by_id":
            result = await this.handleGetLawById(args);
            break;
          case "get_cluster_status":
            result = await this.handleGetClusterStatus();
            break;
          case "get_index_state":
            result = await this.handleGetIndexState();
            break;
          case "get_raw_json_by_id":
            result = await this.handleGetRawJsonById(args);
            break;
          default:
            throw new McpError(
              ErrorCode.MethodNotFound,
              `Unknown tool: ${toolName}`
            );
        }
        
        const duration = Date.now() - startTime;
        
        logger.info('[LegalMCP] === TOOL CALL COMPLETED ===', {
          toolName,
          duration: `${duration}ms`,
          resultType: typeof result,
          hasContent: !!result?.content,
          timestamp: new Date().toISOString()
        });
        
        // Log result preview
        if (result?.content && Array.isArray(result.content)) {
          const textContent = result.content
            .filter((block: any) => block.type === 'text')
            .map((block: any) => block.text)
            .join('\n');
          
          logger.info('[LegalMCP] Result preview:', {
            toolName,
            contentLength: textContent?.length || 0,
            preview: textContent?.substring(0, 300) + (textContent && textContent.length > 300 ? '...' : '')
          });
        }
        
        return result;
      } catch (error: any) {
        const duration = Date.now() - startTime;
        
        logger.error('[LegalMCP] === TOOL CALL FAILED ===', {
          toolName,
          error: error.message || String(error),
          stack: error.stack,
          duration: `${duration}ms`,
          timestamp: new Date().toISOString()
        });
        
        return {
          content: [
            {
              type: "text",
              text: `Error: ${error.message || String(error)}`,
            },
          ],
          isError: true,
        };
      }
    });
  }

  private async handleSearchLaws(args: any) {
    const { query, era, law_type, limit = 5 } = args;
    const cleanedQuery = typeof query === "string" ? query.trim() : "";
    if (!cleanedQuery) {
      return {
        content: [
          {
            type: "text",
            text: "検索キーワードが空です。日本語の法令用語または法令名を指定してください。",
          },
        ],
      };
    }

    const normalizedEra = normalizeEra(era);
    const normalizedLawType = normalizeLawType(law_type);
    const numericLimit = Number.isFinite(Number(limit)) ? Math.floor(Number(limit)) : 5;
    const clampedLimit = Math.max(1, Math.min(numericLimit, 20));

    logger.info(
      `Searching for: '${cleanedQuery}' (Era: ${normalizedEra}, Type: ${normalizedLawType}, Limit: ${clampedLimit})`
    );

    const searchBody = buildSearchBody(cleanedQuery, normalizedEra, normalizedLawType);

    const response = await esClient.search({
      index: INDEX_NAME,
      body: searchBody,
      size: clampedLimit,
    });

    const hits = response.hits.hits;
    const totalRaw: any = response.hits.total;
    const totalHits =
      typeof totalRaw === "object" && totalRaw !== null && typeof totalRaw.value === "number"
        ? totalRaw.value
        : typeof totalRaw === "number"
          ? totalRaw
          : hits.length;

    if (hits.length === 0) {
      return {
        content: [{ type: "text", text: "一致する法令が見つかりませんでした。" }],
      };
    }

    const results: string[] = [
      `該当法令: ${totalHits}件（上位${hits.length}件を表示）`,
    ];

    for (const hit of hits as any[]) {
      const source = hit._source || {};
      const meta = source.meta || {};
      let title = meta.LawTitle_Kanji || "名称不明";
      if (meta.LawTitle_Abbrev) {
        title = `${title} (${meta.LawTitle_Abbrev})`;
      }
      const lawNum = meta.LawNum || "番号不明";
      const lawTypeVal = meta.LawType || "不明";
      const eraDisplay = `${meta.Era || ""} ${meta.Year ?? ""}`.trim() || "不明";
      const lawId = source.law_id;
      const highlight = hit.highlight || {};

      const headings: string[] = [];
      for (const field of ["legal_content.article_caption", "legal_content.article_title"]) {
        const frags: string[] = highlight[field] || [];
        for (const frag of frags) {
          const cleaned = stripHighlightTags(frag).trim();
          if (cleaned && !headings.includes(cleaned)) {
            headings.push(cleaned);
          }
        }
      }

      const sentenceFrags: string[] = (highlight["legal_content.sentence"] || [])
        .map((frag: string) => stripHighlightTags(frag).trim())
        .filter((frag: string) => frag.length > 0);

      let snippet = "";
      if (sentenceFrags.length > 0) {
        snippet = sentenceFrags.join(" ... ");
      } else if (headings.length > 0) {
        snippet = headings.join(" / ");
      } else {
        const content = source.legal_content || {};
        const sentence = content.sentence || "";
        snippet = sentence ? (sentence.substring(0, 300) + "...") : "内容なし";
      }

      const lines = [
        `ID: ${lawId}`,
        `タイトル: ${title}`,
        `法令番号: ${lawNum}`,
        `種別: ${lawTypeVal} | 制定時期: ${eraDisplay}`,
      ];
      if (headings.length > 0 && sentenceFrags.length > 0) {
        lines.push(`該当見出し: ${headings.join(" / ")}`);
      }
      lines.push(`内容抜粋: ${snippet}`);
      lines.push("---");
      results.push(lines.join("\n"));
    }

    return {
      content: [{ type: "text", text: results.join("\n\n") }],
    };
  }

  private async handleGetLawById(args: any) {
    const { law_id } = args;
    logger.info(`Retrieving law: ${law_id}`);

    const response: any = await esClient.get({
      index: INDEX_NAME,
      id: law_id,
    });

    const source = response._source;
    const meta = source.meta || {};
    const content = source.legal_content || {};

    const output = [
      `# ${meta.LawTitle_Kanji || "名称不明"}`,
      `ID: ${law_id}`,
      `法令番号: ${meta.LawNum}`,
      `種別: ${meta.LawType}`,
      `制定時期: ${meta.Era} ${meta.Year}`,
    ];
    if (meta.LawTitle_Abbrev) {
      output.push(`略称: ${meta.LawTitle_Abbrev}`);
    }
    if (meta.LawTitle_Kana) {
      output.push(`読み: ${meta.LawTitle_Kana}`);
    }
    output.push("\n## 法令内容\n");

    for (const field of ["article_title", "article_caption", "sentence", "enact_statement", "appdx_table_title"]) {
      if (content[field]) {
        const labels: { [key: string]: string } = {
          article_title: "条文タイトル",
          article_caption: "条文見出し",
          sentence: "本文",
          enact_statement: "制定文",
          appdx_table_title: "別表タイトル",
        };
        output.push(`### ${labels[field] || field}`);
        output.push(content[field]);
        output.push("");
      }
    }

    const raw = source.raw_full_json || {};
    if (raw.omitted) {
      output.push("\n*注: このドキュメントの完全なRaw JSON構造は、サイズ制限のため省略されました。*");
    }

    return {
      content: [{ type: "text", text: output.join("\n") }],
    };
  }

  private async handleGetClusterStatus() {
    logger.info("Checking cluster status");
    const health = await esClient.cluster.health();
    const countResponse = await esClient.count({ index: INDEX_NAME });

    return {
      content: [
        {
          type: "text",
          text: JSON.stringify({
            status: health.status,
            nodes: health.number_of_nodes,
            document_count: countResponse.count,
            index_name: INDEX_NAME,
          }, null, 2),
        },
      ],
    };
  }

  private async handleGetIndexState() {
    logger.info("Querying index state");
    try {
      const exists = await esClient.indices.exists({ index: INDEX_NAME });
      if (!exists) {
        return {
          content: [{ type: "text", text: `Index '${INDEX_NAME}' does not exist.` }],
          isError: true
        };
      }

      const statsResponse: any = await esClient.indices.stats({ index: INDEX_NAME });
      const stats = statsResponse.indices[INDEX_NAME].total;
      
      const settingsResponse: any = await esClient.indices.getSettings({ index: INDEX_NAME });
      const settings = settingsResponse[INDEX_NAME].settings.index;

      const state = {
        index_name: INDEX_NAME,
        documents: stats.docs.count,
        store_size_bytes: stats.store.size_in_bytes,
        shards: settings.number_of_shards,
        replicas: settings.number_of_replicas
      };

      return {
        content: [{ type: "text", text: JSON.stringify(state, null, 2) }]
      };
    } catch (error: any) {
      logger.error("Failed to get index state:", error);
      return {
        content: [{ type: "text", text: `Error: ${error.message}` }],
        isError: true
      };
    }
  }

  private async logIndexState() {
    try {
      logger.info(`Connecting to Elasticsearch at ${esNode}`);
      
      const exists = await esClient.indices.exists({ index: INDEX_NAME });
      if (exists) {
        const statsResponse: any = await esClient.indices.stats({ index: INDEX_NAME });
        const stats = statsResponse.indices[INDEX_NAME].total;
        
        logger.info(
          `Elasticsearch index '${INDEX_NAME}' state: ` +
          `documents=${stats.docs.count}, ` +
          `store_size=${stats.store.size_in_bytes} bytes`
        );

        const settingsResponse: any = await esClient.indices.getSettings({ index: INDEX_NAME });
        const settings = settingsResponse[INDEX_NAME].settings.index;
        
        logger.info(
          `Index settings: shards=${settings.number_of_shards}, replicas=${settings.number_of_replicas}`
        );
      } else {
        logger.warn(`Index '${INDEX_NAME}' does not exist`);
      }
      logger.info("Elasticsearch client created successfully");
    } catch (error: any) {
      logger.error(`Failed to get Elasticsearch index state: ${error.message}`);
    }
  }

  private async handleGetRawJsonById(args: any) {
    const { law_id } = args;
    logger.info(`Retrieving raw JSON for law: ${law_id}`);

    const response: any = await esClient.get({
      index: INDEX_NAME,
      id: law_id,
    });

    const source = response._source;
    const raw_full_json = source.raw_full_json || {};

    if (!raw_full_json || Object.keys(raw_full_json).length === 0) {
      return {
        content: [
          {
            type: "text",
            text: JSON.stringify({
              law_id,
              error: "raw_full_json field is empty or not available",
              meta: source.meta || {},
            }, null, 2),
          },
        ],
      };
    }

    if (raw_full_json.omitted) {
      return {
        content: [
          {
            type: "text",
            text: JSON.stringify({
              law_id,
              error: "raw_full_json was omitted due to size constraints",
              note: "This document's full JSON structure was not stored",
              meta: source.meta || {},
            }, null, 2),
          },
        ],
      };
    }

    return {
      content: [
        {
          type: "text",
          text: JSON.stringify({
            law_id,
            meta: source.meta || {},
            raw_full_json,
          }, null, 2),
        },
      ],
    };
  }

  async run() {
    const transport = new StdioServerTransport();
    await this.server.connect(transport);
    logger.info("Legal MCP Server running on stdio");
    await this.logIndexState();
  }
}

const server = new LegalMcpServer();
server.run().catch((error) => {
  logger.error("Server error:", error);
  process.exit(1);
});
