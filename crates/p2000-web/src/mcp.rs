//! Ingebouwde **MCP-server** (Model Context Protocol, JSON-RPC 2.0 over Streamable HTTP) op `/mcp`.
//!
//! Alle tools zijn **alleen lezen** en werken rechtstreeks op `db::*`, `StatsCache`, `ExternCache` en de
//! alleen-lezen `Lezer`-verbinding (10 s timeout, max. 2.000 rijen).
//!
//! Voorbeeldvraag in een MCP-client:
//!   "Wat waren de ernstige incidenten in Amstelveen en omstreken van de afgelopen 3 weken?"
//! → de AI kiest `zoek_meldingen` met `zoek: "amstelveen OR uithoorn OR ouderkerk"`, `prio: "high"`, `dagen: 21`.

use std::time::Duration;

use actix_web::{get, post, web, HttpResponse};
use chrono::{Duration as ChronoDuration, Utc};
use serde_json::{json, Value};

use crate::{db, extern_data, State, QUERY_TIMEOUT};

const PROTOCOL_VERSION: &str = "2025-03-26";

pub fn tools_definitie() -> Value {
    json!([
        {
            "name": "zoek_meldingen",
            "description": "Zoek P2000-meldingen in het archief (nieuwste eerst). Ondersteunt EN/OF/NIET in `zoek` (bijv. \"amstelveen OR uithoorn OR ouderkerk\"), tijdbereik (`dagen` of `uren` terug, of `na`/`voor` als RFC 3339), discipline, prioriteit (`high` = A1/P1, `medium` = A2/P2, `low` = B/P3), veiligheidsregio en soort incident.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "zoek": { "type": "string", "description": "Zoekexpressie in meldingtekst (EN/OF/NIET, haakjes, aanhalingstekens)" },
                    "dagen": { "type": "integer", "minimum": 1, "maximum": 90, "description": "Aantal dagen terug vanaf nu" },
                    "uren": { "type": "integer", "minimum": 1, "maximum": 2160, "description": "Aantal uren terug vanaf nu" },
                    "na": { "type": "string", "description": "Vanaf tijdstip (RFC 3339)" },
                    "voor": { "type": "string", "description": "Tot tijdstip (RFC 3339)" },
                    "discipline": { "type": "string", "description": "Komma-gescheiden: ambulance, brandweer, politie, knrm" },
                    "prio": { "type": "string", "description": "Komma-gescheiden: high, medium, low" },
                    "regio": { "type": "string", "description": "Komma-gescheiden veiligheidsregionummers (1..25)" },
                    "incident": { "type": "string", "description": "Komma-gescheiden soortcodes, bijv. woningbrand,reanimatie,traumaheli" },
                    "capcode": { "type": "integer", "description": "Specifieke capcode" },
                    "test": { "type": "boolean", "description": "Testoproepen meenemen (standaard false)" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Max. aantal meldingen (standaard 50)" }
                }
            }
        },
        {
            "name": "lopende_incidenten",
            "description": "Overzicht van lopende (gebundelde) incidenten in de laatste minuten, inclusief `groot` (opschaling).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "minuten": { "type": "integer", "minimum": 5, "maximum": 180, "default": 30 }
                }
            }
        },
        {
            "name": "statistiek",
            "description": "Tellingen van meldingen per discipline, prioriteit, uur, veiligheidsregio en soort incident (per uur gecachet).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "uren": { "type": "integer", "minimum": 1, "maximum": 744, "default": 24, "description": "Aantal uren terug (max. 744 = 31 dagen)" }
                }
            }
        },
        {
            "name": "bundel_detail",
            "description": "Alle meldingen die bij één gebundeld incident horen, chronologisch (oudste eerst).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Bundel-id uit `zoek_meldingen` of `lopende_incidenten`" }
                },
                "required": ["id"]
            }
        },
        {
            "name": "ontvangers_status",
            "description": "Live status van alle P2000-ontvangers (verbinding, laatste bericht, RSSI, accu).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "verkeer_actueel",
            "description": "Actuele files en wegwerkzaamheden in Nederland (ANWB publieke feed, 2 min gecachet).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "surrealql_query",
            "description": "Alleen-lezen SurrealQL-query op de tabel `melding` (10 s timeout, max. 2.000 rijen). Handig voor aggregaties over regio's, straten of trends.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "SurrealQL SELECT-statement" }
                },
                "required": ["query"]
            }
        }
    ])
}

fn maak_filter(args: &Value) -> db::Filter {
    let s = |k: &str| args.get(k).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty()).map(String::from);
    let mut na = s("na");
    if na.is_none() {
        if let Some(u) = args.get("uren").and_then(Value::as_i64) {
            na = Some((Utc::now() - ChronoDuration::hours(u.clamp(1, 2160))).to_rfc3339());
        } else if let Some(d) = args.get("dagen").and_then(Value::as_i64) {
            na = Some((Utc::now() - ChronoDuration::days(d.clamp(1, 90))).to_rfc3339());
        }
    }
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(50).clamp(1, 200) as u32;
    db::Filter {
        limit: Some(limit),
        voor: s("voor"),
        na,
        zoek: s("zoek"),
        discipline: s("discipline"),
        prio: s("prio"),
        capcode: args.get("capcode").and_then(Value::as_u64).map(|c| c as u32),
        regio: s("regio"),
        test: Some(args.get("test").and_then(Value::as_bool).unwrap_or(false)),
        incident: s("incident"),
        q: None,
    }
}

fn ok_tekst(data: &impl serde::Serialize) -> Value {
    let tekst = serde_json::to_string_pretty(data).unwrap_or_else(|_| "{}".into());
    json!({ "content": [{ "type": "text", "text": tekst }] })
}

fn fout_tekst(msg: impl Into<String>) -> Value {
    json!({ "content": [{ "type": "text", "text": msg.into() }], "isError": true })
}

async fn voer_tool_uit(st: &State, naam: &str, args: &Value) -> Value {
    match naam {
        "zoek_meldingen" => {
            let f = maak_filter(args);
            match db::meldingen(&st.db, &f).await {
                Ok(mut v) => {
                    // Compacte samenvatting: geen overbodige geneste velden als het niet hoeft
                    let beknopt: Vec<Value> = v
                        .drain(..)
                        .map(|m| {
                            json!({
                                "id": m.id,
                                "tijd": m.tijd,
                                "discipline": m.discipline,
                                "prio": m.prio,
                                "soort": m.incident,
                                "plaats": m.plaats,
                                "regio": m.regio,
                                "tekst": m.tekst,
                                "bundel": m.bundel,
                                "bundel_n": m.bundel_n,
                                "ziekenhuis": m.ziekenhuis,
                                "capcodes": m.capcodes,
                            })
                        })
                        .collect();
                    ok_tekst(&json!({ "aantal": beknopt.len(), "meldingen": beknopt }))
                }
                Err(e) => fout_tekst(format!("zoek_meldingen fout: {e:#}")),
            }
        }
        "lopende_incidenten" => {
            let min = args.get("minuten").and_then(Value::as_u64).unwrap_or(30).clamp(5, 180) as u32;
            match db::lopend(&st.db, min).await {
                Ok(v) => ok_tekst(&v),
                Err(e) => fout_tekst(format!("lopende_incidenten fout: {e:#}")),
            }
        }
        "statistiek" => {
            let uren = args.get("uren").and_then(Value::as_u64).unwrap_or(24).clamp(1, 744) as u32;
            match db::stats(&st.db, &st.stats, uren).await {
                Ok(s) => ok_tekst(&s),
                Err(e) => fout_tekst(format!("statistiek fout: {e:#}")),
            }
        }
        "bundel_detail" => {
            let Some(id) = args.get("id").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
                return fout_tekst("parameter 'id' ontbreekt");
            };
            match db::bundel(&st.db, id.trim()).await {
                Ok(v) => ok_tekst(&v),
                Err(e) => fout_tekst(format!("bundel_detail fout: {e:#}")),
            }
        }
        "ontvangers_status" => match db::nodes(&st.db).await {
            Ok(v) => ok_tekst(&v),
            Err(e) => fout_tekst(format!("ontvangers_status fout: {e:#}")),
        },
        "verkeer_actueel" => ok_tekst(&extern_data::verkeer(&st.extern_cache).await),
        "surrealql_query" => {
            let Some(q) = args.get("query").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) else {
                return fout_tekst("parameter 'query' ontbreekt");
            };
            let Some(lezer) = &st.lezer else {
                return fout_tekst("alleen-lezen databasegebruiker is niet ingesteld op de server");
            };
            match tokio::time::timeout(QUERY_TIMEOUT, db::vrije_query(&lezer.db, q.to_string())).await {
                Ok(Ok(r)) => ok_tekst(&r),
                Ok(Err(e)) => fout_tekst(format!("query fout: {e:#}")),
                Err(_) => fout_tekst("query timeout (max. 10 s)"),
            }
        }
        _ => fout_tekst(format!("onbekende tool: {naam}")),
    }
}

fn jsonrpc_ok(id: Value, result: Value) -> HttpResponse {
    HttpResponse::Ok()
        .insert_header(("Access-Control-Allow-Origin", "*"))
        .json(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn jsonrpc_err(id: Value, code: i32, message: impl Into<String>) -> HttpResponse {
    HttpResponse::Ok()
        .insert_header(("Access-Control-Allow-Origin", "*"))
        .json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message.into() } }))
}

#[get("/mcp")]
pub async fn mcp_info() -> HttpResponse {
    HttpResponse::Ok()
        .insert_header(("Access-Control-Allow-Origin", "*"))
        .json(json!({
            "name": "p2000",
            "protocolVersion": PROTOCOL_VERSION,
            "transport": "streamable-http (POST /mcp)",
            "readOnly": true,
            "tools": tools_definitie().as_array().map(|a| a.iter().filter_map(|t| t["name"].as_str()).collect::<Vec<_>>()).unwrap_or_default()
        }))
}

#[post("/mcp")]
pub async fn mcp_post(st: web::Data<State>, body: web::Json<Value>) -> HttpResponse {
    let id = body.get("id").cloned().unwrap_or(Value::Null);
    let method = body.get("method").and_then(Value::as_str).unwrap_or("");
    let params = body.get("params").cloned().unwrap_or_else(|| json!({}));

    match method {
        "initialize" => jsonrpc_ok(
            id,
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "p2000", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Alleen-lezen P2000 MCP-server voor Nederland. Gebruik zoek_meldingen voor vragen over incidenten in een plaats, regio of periode (bijv. zoek: \"amstelveen OR uithoorn OR ouderkerk\", prio: \"high\", dagen: 21). Gebruik bundel_detail om alle opschalingen van één incident te zien."
            }),
        ),
        "notifications/initialized" | "notifications/cancelled" => HttpResponse::Accepted()
            .insert_header(("Access-Control-Allow-Origin", "*"))
            .finish(),
        "ping" => jsonrpc_ok(id, json!({})),
        "tools/list" => jsonrpc_ok(id, json!({ "tools": tools_definitie() })),
        "tools/call" => {
            let Some(naam) = params.get("name").and_then(Value::as_str) else {
                return jsonrpc_err(id, -32602, "params.name ontbreekt");
            };
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            jsonrpc_ok(id, voer_tool_uit(&st, naam, &args).await)
        }
        _ => jsonrpc_err(id, -32601, format!("onbekende methode: {method}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_met_dagen_en_prio() {
        let f = maak_filter(&json!({ "zoek": "amstelveen OR uithoorn", "prio": "high", "dagen": 14, "limit": 25 }));
        assert_eq!(f.zoek.as_deref(), Some("amstelveen OR uithoorn"));
        assert_eq!(f.prio.as_deref(), Some("high"));
        assert_eq!(f.limit, Some(25));
        assert_eq!(f.test, Some(false));
        assert!(f.na.is_some());
    }

    #[test]
    fn tools_lijst_is_compleet() {
        let t = tools_definitie();
        let arr = t.as_array().unwrap();
        assert_eq!(arr.len(), 7);
        assert!(arr.iter().any(|x| x["name"] == "zoek_meldingen"));
        assert!(arr.iter().any(|x| x["name"] == "surrealql_query"));
    }
}
