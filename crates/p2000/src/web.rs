use crate::{opslag::{self, Filter, Opslag}, State};
use actix_web::{web, App, HttpRequest, HttpResponse as Antwoord, HttpServer};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use tokio::sync::broadcast::error::RecvError;

type Data = web::Data<State>;

pub fn server(st: Arc<State>, adres: std::net::SocketAddr, mcp: bool) -> std::io::Result<actix_web::dev::Server> {
    Ok(HttpServer::new(move || {
        let mut app = App::new().app_data(Data::from(st.clone()))
            .app_data(web::JsonConfig::default().limit(8192))
            .route("/api/live",web::get().to(live))
            .route("/api/sse",web::get().to(sse))
            .route("/api/nodes",web::get().to(|st: Data| async move { Antwoord::Ok().json(nodes(&st)) }))
            .route("/api/masten",web::get().to(|st: Data| async move { Antwoord::Ok().json(&st.masten) }))
            .route("/api/{naam:meldingen|stats|lopend}", web::get().to(lijst))
            .route("/api/{soort:melding|bundel}/{id:[0-9]+}",web::get().to(detail))
            .route("/{soort:melding|incident}/{id:[0-9]+}", web::get().to(deel))
            .route("/app", web::get().to(|| async { Antwoord::PermanentRedirect().insert_header(("Location","/app/")).finish() }));
        if mcp { app = app.route("/mcp",web::post().to(rpc)); }
        app.default_service(web::get().to(bestand))
    }).workers(1).worker_max_blocking_threads(3).shutdown_timeout(3).bind(adres)?.run())
}

fn nodes(st: &State) -> Value {
    json!(st.nodes.lock().unwrap().values().collect::<Vec<_>>())
}

async fn query(st: Data, f: impl FnOnce(&dyn Opslag) -> anyhow::Result<Value> + Send + 'static)
    -> actix_web::Result<Value> {
    web::block(move || f(st.db.lock().unwrap().as_ref())).await?
        .map_err(|e| { tracing::warn!("lokale vraag: {e}"); actix_web::error::ErrorBadRequest("vraag mislukt") })
}

#[derive(serde::Deserialize)]
struct Periode { uren: Option<u32>, minuten: Option<u32> }

async fn lijst(st: Data, naam: web::Path<String>, f: web::Query<Filter>, p: web::Query<Periode>)
    -> actix_web::Result<Antwoord> {
    let data = query(st,move |db| Ok(match naam.as_str() {
        "stats" => json!(db.stats(p.uren.unwrap_or(24))?),
        "lopend" => json!(opslag::lopend(db,p.minuten.unwrap_or(30))?),
        _ => json!(db.meldingen(f.into_inner())?),
    })).await?;
    Ok(Antwoord::Ok().json(data))
}

async fn detail(st: Data, pad: web::Path<(String,String)>) -> actix_web::Result<Antwoord> {
    let (soort,id) = pad.into_inner();
    let data = query(st,move |db| {
        let bundel = soort == "bundel";
        let mut ms = db.detail(&id,bundel)?;
        Ok(if bundel { json!(ms) } else { json!(ms.pop()) })
    }).await?;
    Ok(Antwoord::Ok().json(data))
}

async fn deel(pad: web::Path<(String,String)>) -> Antwoord {
    let (soort,id) = pad.into_inner();
    Antwoord::Found().insert_header(("Location",format!("/app/#{soort}={id}"))).finish()
}

fn hallo() -> String { json!({"type":"hallo","versie":env!("CARGO_PKG_VERSION")}).to_string() }

async fn live(req: HttpRequest, body: web::Payload, st: Data) -> actix_web::Result<Antwoord> {
    let (resp,mut ws,mut inkomend) = actix_ws::handle(&req,body)?;
    let mut rx = st.live.subscribe();
    actix_web::rt::spawn(async move {
        if ws.text(hallo()).await.is_err() { return; }
        let mut ping = tokio::time::interval(Duration::from_secs(20));
        loop {
            tokio::select! {
                m = rx.recv() => match m {
                    Ok(t) => if ws.text(t).await.is_err() { break; },
                    Err(_) => break,
                },
                m = inkomend.next() => match m {
                    Some(Ok(actix_ws::Message::Ping(b))) => if ws.pong(&b).await.is_err() { break; },
                    Some(Ok(actix_ws::Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                },
                _ = ping.tick() => if ws.ping(b"").await.is_err() { break; },
            }
        }
        let _ = ws.close(None).await;
    });
    Ok(resp)
}

async fn sse(st: Data) -> Antwoord {
    let data = |t| Ok::<_,actix_web::Error>(web::Bytes::from(format!("data: {t}\n\n")));
    let begin = futures_util::stream::once(async move { data(hallo()) });
    let rest = futures_util::stream::unfold(st.live.subscribe(), move |mut rx| async move {
        loop {
            match tokio::time::timeout(Duration::from_secs(20),rx.recv()).await {
                Ok(Ok(t)) => return Some((data(t),rx)),
                Ok(Err(RecvError::Lagged(_))) => continue,
                Ok(Err(RecvError::Closed)) => return None,
                Err(_) => return Some((Ok(web::Bytes::from_static(b": ping\n\n")),rx)),
            }
        }
    });
    Antwoord::Ok().content_type("text/event-stream").insert_header(("Cache-Control","no-store"))
        .streaming(begin.chain(rest))
}

fn tools() -> Value {
    let getal = json!({"type":"integer","minimum":1});
    let tekst = json!({"type":"string"});
    let tool = |naam: &str, uitleg: &str, velden: Value| json!({
        "name":naam,"description":uitleg,"inputSchema":{"type":"object","properties":velden,"additionalProperties":false}
    });
    json!([
        tool("zoek_meldingen","Lokale meldingen, nieuwste eerst. Zoek met EN/OF/NIET. Prio high is spoed, geen bewijs van ernst. Maximaal 200 per pagina; voor en na in RFC 3339.",
            json!({"zoek":tekst,"dagen":getal,"uren":getal,"na":tekst,"voor":tekst,"prio":tekst,
                "discipline":tekst,"incident":tekst,"regio":tekst,"capcode":getal,"limit":getal,"test":{"type":"boolean"}})),
        tool("bundel_detail","Meldingen in één vermoedelijk incident op basis van postcode en tijd.",json!({"id":tekst})),
        tool("statistiek","Lokale tellingen per uur, maximaal 744 uur.",json!({"uren":getal})),
        tool("lopende_incidenten","Recente inzetten, maximaal 180 minuten.",json!({"minuten":getal})),
        tool("ontvangers_status","Status van de lokale ontvangers.",json!({}))
    ])
}

fn vraag(db: &dyn Opslag, naam: &str, args: Value) -> anyhow::Result<Value> {
    let getal = |k: &str, standaard: u32| args[k].as_u64().unwrap_or(standaard.into()).min(u32::MAX.into()) as u32;
    Ok(match naam {
        "zoek_meldingen" => {
            let uren = getal("uren",getal("dagen",1).saturating_mul(24)).clamp(1,2160);
            let mut f: Filter = serde_json::from_value(args)?;
            f.limit = Some(f.limit.unwrap_or(50).clamp(1,200));
            f.test.get_or_insert(false);
            f.na.get_or_insert_with(|| (chrono::Utc::now()-chrono::Duration::hours(uren.into())).to_rfc3339());
            let max = f.limit;
            let ms = db.meldingen(f)?;
            json!({"aantal":ms.len(),"limiet_bereikt":Some(ms.len() as u32)==max,"meldingen":ms})
        }
        "statistiek" => json!(db.stats(getal("uren",24))?),
        "lopende_incidenten" => json!(opslag::lopend(db,getal("minuten",30))?),
        "bundel_detail" => json!(db.detail(args["id"].as_str().ok_or_else(||anyhow::anyhow!("id ontbreekt"))?,true)?),
        _ => anyhow::bail!("onbekende tool"),
    })
}

async fn rpc(req: HttpRequest, st: Data, body: web::Json<Value>) -> Antwoord {
    if req.headers().contains_key("origin") { return Antwoord::Forbidden().finish(); }
    let id = &body["id"];
    let fout = |code,msg: &str| Antwoord::Ok().json(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}}));
    if body["jsonrpc"] != "2.0" { return fout(-32600,"ongeldig verzoek"); }
    if body.get("id").is_none() { return Antwoord::Accepted().finish(); }
    let resultaat = match body["method"].as_str() {
        Some("initialize") => json!({"protocolVersion":"2025-03-26","capabilities":{"tools":{}},
            "serverInfo":{"name":"p2000","version":env!("CARGO_PKG_VERSION")}}),
        Some("ping") => json!({}),
        Some("tools/list") => json!({"tools":tools()}),
        Some("tools/call") => {
            let Some(naam) = body["params"]["name"].as_str() else { return fout(-32602,"naam ontbreekt"); };
            let naam = naam.to_owned();
            let args = body["params"].get("arguments").cloned().unwrap_or(json!({}));
            let waarde = if naam == "ontvangers_status" { nodes(&st) } else {
                match query(st,move |db| vraag(db,&naam,args)).await {
                    Ok(v) => v, Err(_) => return fout(-32602,"ongeldige tool of argumenten"),
                }
            };
            json!({"content":[{"type":"text","text":waarde.to_string()}]})
        }
        _ => return fout(-32601,"onbekende methode"),
    };
    Antwoord::Ok().json(json!({"jsonrpc":"2.0","id":id,"result":resultaat}))
}

#[cfg(not(feature="embed-web"))]
async fn bestand(_: HttpRequest) -> Antwoord { Antwoord::NotFound().finish() }

#[cfg(feature="embed-web")]
async fn bestand(req: HttpRequest) -> Antwoord {
    macro_rules! asset {
        ($naam:literal) => { include_bytes!(concat!("../../../dist/web/", $naam)).as_slice() };
    }
    let html = "text/html; charset=utf-8";
    let (type_,bytes,br) = match req.path() {
        "/" | "/index.html" => (html,asset!("index.html"),false),
        "/app/" | "/app/index.html" => (html,asset!("app/index.html"),false),
        "/android.html" => (html,asset!("android.html"),false),
        "/icon-192.png" => ("image/png",asset!("icon-192.png"),false),
        "/icon-512.png" => ("image/png",asset!("icon-512.png"),false),
        "/apple-touch-icon.png" => ("image/png",asset!("apple-touch-icon.png"),false),
        "/icon.svg" => ("image/svg+xml",asset!("icon.svg"),false),
        "/manifest.json" => ("application/manifest+json",asset!("manifest.json"),false),
        "/sw.js" => ("text/javascript",asset!("sw.js"),false),
        "/p2000-ui.js" => ("text/javascript",asset!("p2000-ui.js.br"),true),
        "/p2000-ui_bg.wasm" => ("application/wasm",asset!("p2000-ui_bg.wasm.br"),true),
        _ => return Antwoord::NotFound().finish(),
    };
    let mut r = Antwoord::Ok();
    r.content_type(type_);
    if br {
        r.insert_header(("Vary","Accept-Encoding")).insert_header(("Cache-Control","public, max-age=300"));
        let accept = req.headers().get("accept-encoding").and_then(|v| v.to_str().ok()).unwrap_or("");
        if accept.split(',').any(|v| v.trim().eq_ignore_ascii_case("br")) {
            r.insert_header(("Content-Encoding","br"));
        } else {
            // HTTP op het lokale netwerk: browsers vragen vaak geen Brotli.
            let mut uit = Vec::new();
            if brotli_decompressor::BrotliDecompress(&mut &bytes[..],&mut uit).is_err() {
                return Antwoord::InternalServerError().finish();
            }
            return r.body(uit);
        }
    }
    r.body(web::Bytes::from_static(bytes))
}
