import os
import re
from typing import Any, Dict, List, Optional

from . import es_client, get_settings, logger, mcp

settings = get_settings()

INDEX_NAME = settings.index.name

ERA_MAP: Dict[str, str] = {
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
}

LAW_TYPE_MAP: Dict[str, str] = {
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
}

CONTENT_SEARCH_FIELDS: List[str] = [
    "legal_content.article_caption^3",
    "legal_content.article_title^2",
    "legal_content.sentence^1.5",
    "legal_content.enact_statement",
    "legal_content.appdx_table_title",
    "legal_content.fig_struct_title",
]


def _normalize_era(era: Optional[str]) -> Optional[str]:
    if not era:
        return None
    cleaned = era.strip()
    if not cleaned:
        return None
    return ERA_MAP.get(cleaned.lower(), ERA_MAP.get(cleaned, cleaned))


def _normalize_law_type(law_type: Optional[str]) -> Optional[str]:
    if not law_type:
        return None
    cleaned = law_type.strip()
    if not cleaned:
        return None
    return LAW_TYPE_MAP.get(cleaned.lower(), LAW_TYPE_MAP.get(cleaned, cleaned))


def _escape_wildcard(value: str) -> str:
    return value.replace("\\", "\\\\").replace("*", "\\*").replace("?", "\\?")


def _strip_highlight_tags(text: str) -> str:
    return text.replace("<em>", "").replace("</em>", "")


def _build_search_body(
    query: str, era: Optional[str], law_type: Optional[str]
) -> Dict[str, Any]:
    tokens: List[str] = []
    seen = set()
    for token in re.split(r"[\s\u3000]+", query):
        if token and token not in seen:
            seen.add(token)
            tokens.append(token)

    should_clauses: List[Dict[str, Any]] = [
        # Exact keyword matches on law title / abbreviation / law number
        {"term": {"meta.LawTitle_Kanji": {"value": query, "boost": 15.0}}},
        {"term": {"meta.LawTitle_Abbrev": {"value": query, "boost": 12.0}}},
        {"term": {"meta.LawNum": {"value": query, "boost": 12.0}}},
        {"term": {"meta.LawTitle_Kana": {"value": query, "boost": 10.0}}},
        # Full-text search on Kuromoji-analyzed legal content fields
        {
            "multi_match": {
                "query": query,
                "fields": CONTENT_SEARCH_FIELDS,
                "type": "best_fields",
                "tie_breaker": 0.3,
                "minimum_should_match": "2<75%",
            }
        },
        # Phrase proximity boost for multi-term legal concepts
        {
            "multi_match": {
                "query": query,
                "fields": [
                    "legal_content.article_caption^4",
                    "legal_content.sentence^2",
                ],
                "type": "phrase",
                "slop": 5,
            }
        },
    ]

    # Partial keyword matches on title/abbreviation/law number (keyword fields are not tokenized)
    for token in tokens[:5]:
        if len(token) >= 2:
            escaped = _escape_wildcard(token)
            pattern = f"*{escaped}*"
            should_clauses.extend(
                [
                    {"wildcard": {"meta.LawTitle_Kanji": {"value": pattern, "boost": 6.0}}},
                    {"wildcard": {"meta.LawTitle_Abbrev": {"value": pattern, "boost": 5.0}}},
                    {"wildcard": {"meta.LawTitle_Kana": {"value": pattern, "boost": 4.0}}},
                    {"wildcard": {"meta.LawNum": {"value": pattern, "boost": 4.0}}},
                ]
            )

    filters: List[Dict[str, Any]] = []
    if era:
        filters.append({"term": {"meta.Era": era}})
    if law_type:
        filters.append({"term": {"meta.LawType": law_type}})

    return {
        "_source": {"excludes": ["raw_full_json"]},
        "query": {
            "bool": {
                "should": should_clauses,
                "minimum_should_match": 1,
                "filter": filters,
            }
        },
        "highlight": {
            "fields": {
                "legal_content.sentence": {
                    "fragment_size": 300,
                    "number_of_fragments": 3,
                    "no_match_size": 300,
                },
                "legal_content.article_caption": {
                    "fragment_size": 150,
                    "number_of_fragments": 3,
                },
                "legal_content.article_title": {
                    "fragment_size": 150,
                    "number_of_fragments": 2,
                },
            },
            "pre_tags": ["<em>"],
            "post_tags": ["</em>"],
        },
    }


@mcp.tool()
async def search_laws(
    query: str,
    era: Optional[str] = None,
    law_type: Optional[str] = None,
    limit: int = 5,
) -> str:
    """
    Search the Japanese e-Gov Laws & Regulations database (indexed in Japanese with Kuromoji).

    Best practices for high-quality results:
    - Always query in Japanese using formal legal terms or law titles (translate non-Japanese questions into Japanese legal keywords first).
    - Use concise space-separated keywords rather than long conversational sentences (e.g., "労働基準法 解雇予告", "民法 賃貸借 敷金", "個人情報保護").
    - Omit `era` and `law_type` unless explicitly requested: `era` is the original enactment era (e.g., 民法/刑法 are "Meiji", 憲法/労働基準法 are "Showa"), not the latest amendment era.
    - Returns law IDs, metadata, matched article headings, and up to 3 relevant excerpts per law. Use `get_law_by_id` with a returned ID when you need the full text.

    Args:
        query: Concise Japanese legal keywords, law title, abbreviation, or law number (e.g., "日本国憲法", "労働基準法 解雇予告", "民法 損害賠償", "平成十九年法律第五十一号").
        era: Optional original enactment era filter. Allowed values: "Meiji" (明治), "Taisho" (大正), "Showa" (昭和), "Heisei" (平成), "Reiwa" (令和). Omit unless specifically filtering by enactment era.
        law_type: Optional law category filter. Allowed values: "Constitution" (憲法), "Act" (法律), "CabinetOrder" (政令), "ImperialOrder" (勅令), "MinisterialOrdinance" (府省令), "Rule" (規則), "Misc" (その他). Omit unless specifically needed.
        limit: Maximum number of laws to return (1-20, default is 5).
    """
    cleaned_query = query.strip()
    if not cleaned_query:
        return "Query must not be empty. Please provide Japanese legal keywords or a law title."

    normalized_era = _normalize_era(era)
    normalized_law_type = _normalize_law_type(law_type)
    clamped_limit = max(1, min(limit, 20))

    logger.info(
        f"Searching for: '{cleaned_query}' (Era: {normalized_era}, Type: {normalized_law_type}, Limit: {clamped_limit})"
    )

    search_body = _build_search_body(cleaned_query, normalized_era, normalized_law_type)

    try:
        logger.debug(f"Executing search with body: {search_body}")
        response = es_client.search(
            index=INDEX_NAME, body=search_body, size=clamped_limit
        )
        hits = response["hits"]["hits"]
        total_raw = response["hits"].get("total", len(hits))
        total_hits = (
            total_raw.get("value", len(hits))
            if isinstance(total_raw, dict)
            else total_raw
        )
        logger.info(f"Search returned {len(hits)} of {total_hits} total results")

        if not hits:
            return "No matching laws found."

        results = [f"Found {total_hits} matching laws (showing top {len(hits)}):"]
        for hit in hits:
            source = hit["_source"]
            meta = source.get("meta", {})
            title = meta.get("LawTitle_Kanji") or "Unknown Title"
            abbrev = meta.get("LawTitle_Abbrev")
            if abbrev:
                title = f"{title} ({abbrev})"
            law_num = meta.get("LawNum") or "Unknown Num"
            law_type_val = meta.get("LawType") or "Unknown"
            era_val = meta.get("Era") or ""
            year_val = meta.get("Year")
            era_display = f"{era_val} {year_val}".strip() if era_val or year_val else "Unknown"
            law_id = source.get("law_id")

            highlight = hit.get("highlight", {})

            # Collect matched headings (article_caption and article_title)
            headings: List[str] = []
            for field in ["legal_content.article_caption", "legal_content.article_title"]:
                for frag in highlight.get(field, []):
                    cleaned = _strip_highlight_tags(frag).strip()
                    if cleaned and cleaned not in headings:
                        headings.append(cleaned)

            # Collect up to 3 highlighted sentence fragments
            sentence_frags = [
                _strip_highlight_tags(frag).strip()
                for frag in highlight.get("legal_content.sentence", [])
                if frag and frag.strip()
            ]
            if sentence_frags:
                snippet = " ... ".join(sentence_frags)
            elif headings:
                snippet = " / ".join(headings)
            else:
                content = source.get("legal_content", {})
                sentence = content.get("sentence", "")
                snippet = (
                    sentence[:300] + "..." if sentence else "No content available."
                )

            lines = [
                f"ID: {law_id}",
                f"Title: {title}",
                f"Law Number: {law_num}",
                f"Type: {law_type_val} | Enacted: {era_display}",
            ]
            if headings and sentence_frags:
                lines.append(f"Matched Headings: {' / '.join(headings)}")
            lines.append(f"Snippet: {snippet}")
            lines.append("---")
            results.append("\n".join(lines))

        return "\n\n".join(results)

    except Exception as e:
        logger.error(f"Search error: {str(e)}")
        return f"An error occurred during search: {str(e)}"


@mcp.tool()
async def get_law_by_id(law_id: str) -> str:
    """
    Retrieve the full structured text and metadata of a specific Japanese law by its ID.

    Use this after `search_laws` when you need the complete text of a specific law.
    Note: Major statutes (e.g., Civil Code, Companies Act) can be very long.

    Args:
        law_id: The unique law identifier returned by `search_laws` (e.g., '419AC1000000051_20260521_504AC0000000048').
    """
    logger.info(f"Retrieving law: {law_id}")

    try:
        logger.info(f"Retrieving law by ID: {law_id}")
        response = es_client.get(index=INDEX_NAME, id=law_id)
        logger.info(f"Successfully retrieved law: {law_id}")
        source = response["_source"]

        meta = source.get("meta", {})
        content = source.get("legal_content", {})

        # Format the output
        output = [
            f"# {meta.get('LawTitle_Kanji', 'Unknown Law')}",
            f"ID: {law_id}",
            f"Law Number: {meta.get('LawNum')}",
            f"Type: {meta.get('LawType')}",
            f"Era: {meta.get('Era')} {meta.get('Year')}",
        ]
        if meta.get("LawTitle_Abbrev"):
            output.append(f"Abbreviation: {meta.get('LawTitle_Abbrev')}")
        if meta.get("LawTitle_Kana"):
            output.append(f"Kana: {meta.get('LawTitle_Kana')}")
        output.append("\n## Legal Content\n")

        # Group sentences by type if available
        for field in [
            "article_title",
            "article_caption",
            "sentence",
            "enact_statement",
            "appdx_table_title",
        ]:
            if field in content and content[field]:
                output.append(f"### {field.replace('_', ' ').title()}")
                output.append(content[field])
                output.append("")

        # Note if raw JSON was omitted
        raw = source.get("raw_full_json", {})
        if isinstance(raw, dict) and raw.get("omitted"):
            output.append(
                "\n*Note: Full raw JSON structure was omitted for this document due to size.*"
            )

        return "\n".join(output)

    except Exception as e:
        logger.error(f"Retrieval error: {str(e)}")
        return f"Law with ID '{law_id}' not found or error occurred: {str(e)}"


@mcp.tool()
async def get_cluster_status() -> Dict[str, Any]:
    """Get Elasticsearch cluster health and document count for diagnostics. Do not use for answering legal questions."""
    logger.info("Checking cluster status")
    try:
        health = es_client.cluster.health()
        count = es_client.count(index=INDEX_NAME)["count"]
        logger.info(f"Cluster status: {health['status']}, Documents: {count}")
        return {
            "status": health["status"],
            "nodes": health["number_of_nodes"],
            "document_count": count,
            "index_name": INDEX_NAME,
        }
    except Exception as e:
        logger.error(f"Failed to get cluster status: {str(e)}")
        return {"error": str(e)}


@mcp.tool()
async def get_raw_json_by_id(law_id: str) -> Dict[str, Any]:
    """
    Retrieve the raw nested e-Gov JSON structure for a specific Japanese law by its ID.

    Only use when exact hierarchical article/paragraph/item structure is required, as responses can be very large
    and may be omitted for very large laws. Prefer `get_law_by_id` for readable legal text.

    Args:
        law_id: The unique law identifier returned by `search_laws` (e.g., '419AC1000000051_20260521_504AC0000000048').

    Returns:
        Dict containing the raw_full_json data or error information.
    """
    logger.info(f"Retrieving raw JSON for law: {law_id}")

    try:
        # Fetch the document from Elasticsearch
        response = es_client.get(index=INDEX_NAME, id=law_id)
        source = response["_source"]

        # Extract raw_full_json
        raw_full_json = source.get("raw_full_json", {})

        if not raw_full_json:
            logger.warning(f"No raw_full_json found for law ID: {law_id}")
            return {
                "law_id": law_id,
                "error": "raw_full_json field is empty or not available",
                "meta": source.get("meta", {}),
            }

        # Check if it was marked as omitted
        if isinstance(raw_full_json, dict) and raw_full_json.get("omitted"):
            logger.warning(f"raw_full_json was omitted for law ID: {law_id}")
            return {
                "law_id": law_id,
                "error": "raw_full_json was omitted due to size constraints",
                "note": "This document's full JSON structure was not stored",
                "meta": source.get("meta", {}),
            }

        logger.info(f"Successfully retrieved raw_full_json for law: {law_id}")
        logger.debug(
            f"raw_full_json type: {type(raw_full_json)}, keys: {list(raw_full_json.keys()) if isinstance(raw_full_json, dict) else 'N/A'}"
        )

        # Return the complete raw JSON along with metadata
        return {
            "law_id": law_id,
            "meta": source.get("meta", {}),
            "raw_full_json": raw_full_json,
        }

    except Exception as e:
        logger.error(f"Failed to retrieve raw JSON for law ID '{law_id}': {str(e)}")
        return {"law_id": law_id, "error": f"Law not found or error occurred: {str(e)}"}
